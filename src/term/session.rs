//! Um processo num pseudo-terminal, com a grade mantida pelo alacritty_terminal.
//!
//! Três threads por sessão, todas bloqueadas quando não há trabalho: leitura,
//! escrita e espera do processo. Um terminal parado não gasta CPU.

use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};

use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    grid::Dimensions,
    index::{Column, Line, Point},
    term::{cell::Flags, Config, Osc52, Term, TermMode},
    vte::ansi::{Processor, Rgb},
};
use anyhow::{Context as _, Result};
use parking_lot::{FairMutex, Mutex};
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};

use super::palette;
use crate::process::Process;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dims {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for Dims {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// O que a interface precisa saber sobre a sessão.
#[derive(Debug)]
pub enum SessionEvent {
    Output,
    Bell,
    CopyToClipboard(String),
    Exited(i32),
}

#[derive(Clone, Debug)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub path_env: Option<String>,
    pub env: Vec<(String, String)>,
    pub unset_env: Vec<String>,
}

#[derive(Clone)]
pub struct Proxy {
    input: mpsc::Sender<Vec<u8>>,
    ui: async_channel::Sender<SessionEvent>,
    size: Arc<Mutex<WindowSize>>,
    rang: Arc<AtomicBool>,
}

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        match event {
            Event::PtyWrite(text) => {
                self.input.send(text.into_bytes()).ok();
            }
            Event::ColorRequest(index, format) => {
                let c = palette::default_rgb(index);
                let rgb = Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 };
                self.input.send(format(rgb).into_bytes()).ok();
            }
            Event::TextAreaSizeRequest(format) => {
                let size = *self.size.lock();
                self.input.send(format(size).into_bytes()).ok();
            }
            Event::ClipboardStore(_, text) => {
                self.ui.try_send(SessionEvent::CopyToClipboard(text)).ok();
            }
            // Um programa pode tocar milhares de vezes; uma na fila basta.
            Event::Bell => {
                if !self.rang.swap(true, Ordering::AcqRel) {
                    self.ui.try_send(SessionEvent::Bell).ok();
                }
            }
            // Ler a área de transferência a pedido do programa fica bloqueado:
            // o conteúdo pode ser uma senha.
            _ => {}
        }
    }
}

pub struct Session {
    pub term: Arc<FairMutex<Term<Proxy>>>,
    input: mpsc::Sender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    size: Arc<Mutex<WindowSize>>,
    pub dims: Dims,
    pid: Option<u32>,
    exited: Arc<AtomicBool>,
    /// Alguém o encerrou com um sinal; o código sozinho pareceria uma falha comum.
    stopped: Arc<AtomicBool>,
    /// Marcado pela thread de leitura e limpo pela interface: junta várias
    /// leituras num único redesenho.
    pub dirty: Arc<AtomicBool>,
    /// O mesmo para a campainha.
    pub rang: Arc<AtomicBool>,
}

impl Session {
    pub fn spawn(
        launch: &Launch,
        dims: Dims,
    ) -> Result<(Session, async_channel::Receiver<SessionEvent>)> {
        let pair = native_pty_system().openpty(PtySize {
            rows: dims.rows as u16,
            cols: dims.cols as u16,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let mut cmd = CommandBuilder::new(&launch.program);
        cmd.args(&launch.args);
        cmd.cwd(&launch.cwd);
        if let Some(path) = &launch.path_env {
            cmd.env("PATH", path);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "enxame");
        for (key, value) in &launch.env {
            cmd.env(key, value);
        }
        for key in &launch.unset_env {
            cmd.env_remove(key);
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("não consegui iniciar “{}”", launch.program))?;
        drop(pair.slave);
        let pid = child.process_id();

        let (ui_tx, ui_rx) = async_channel::unbounded();
        let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
        let size = Arc::new(Mutex::new(WindowSize {
            num_lines: dims.rows as u16,
            num_cols: dims.cols as u16,
            cell_width: 8,
            cell_height: 18,
        }));
        let rang = Arc::new(AtomicBool::new(false));
        let proxy = Proxy {
            input: input_tx.clone(),
            ui: ui_tx.clone(),
            size: size.clone(),
            rang: rang.clone(),
        };
        let config = Config {
            scrolling_history: 5_000,
            kitty_keyboard: true,
            osc52: Osc52::OnlyCopy,
            ..Config::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &dims, proxy)));

        let mut writer = pair.master.take_writer()?;
        std::thread::Builder::new().name("pty-escrita".into()).spawn(move || {
            while let Ok(bytes) = input_rx.recv() {
                if writer.write_all(&bytes).and_then(|_| writer.flush()).is_err() {
                    break;
                }
            }
        })?;

        let mut reader = pair.master.try_clone_reader()?;
        let fd = pair.master.as_raw_fd();
        let dirty = Arc::new(AtomicBool::new(false));
        let reader_thread = {
            let (term, dirty, ui) = (term.clone(), dirty.clone(), ui_tx.clone());
            std::thread::Builder::new().name("pty-leitura".into()).spawn(move || {
                let wake = || {
                    if !dirty.swap(true, Ordering::AcqRel) {
                        ui.try_send(SessionEvent::Output).ok();
                    }
                };
                let mut parser: Processor = Processor::new();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    // Um quadro sincronizado (modo 2026) aberto e nunca fechado
                    // congelaria a tela; depois de 150 ms ele é liberado.
                    if parser.sync_bytes_count() > 0 && !readable(fd, 150) {
                        parser.stop_sync(&mut *term.lock());
                        wake();
                    }
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            parser.advance(&mut *term.lock(), &buf[..n]);
                            wake();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
                parser.stop_sync(&mut *term.lock());
                wake();
            })?
        };

        let exited = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        {
            let (exited, stopped) = (exited.clone(), stopped.clone());
            std::thread::Builder::new().name("pty-fim".into()).spawn(move || {
                let end = child.wait();
                let by = end.as_ref().ok().and_then(|s| s.signal());
                stopped.store(end.is_err() || by.is_some_and(asks_to_stop), Ordering::Release);
                let code = end.map(|s| s.exit_code() as i32).unwrap_or(-1);
                exited.store(true, Ordering::Release);
                // Dá à leitura a chance de entregar as últimas linhas.
                for _ in 0..20 {
                    if reader_thread.is_finished() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                ui_tx.try_send(SessionEvent::Exited(code)).ok();
            })?;
        }

        let session = Session {
            term,
            input: input_tx,
            master: pair.master,
            size,
            dims,
            pid,
            exited,
            stopped,
            dirty,
            rang,
        };
        Ok((session, ui_rx))
    }

    /// O programa não terminou sozinho: um sinal o encerrou.
    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// `false`: o programa fechou e ninguém vai ler.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) -> bool {
        !self.exited.load(Ordering::Acquire) && self.input.send(bytes.into()).is_ok()
    }

    pub fn paste(&self, text: &str) -> bool {
        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
        self.write(encode_paste(text, bracketed))
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    /// Devolve `true` quando o tamanho mudou.
    pub fn resize(&mut self, dims: Dims, cell_width: f32, cell_height: f32) -> bool {
        if dims == self.dims {
            return false;
        }
        self.dims = dims;
        *self.size.lock() = WindowSize {
            num_lines: dims.rows as u16,
            num_cols: dims.cols as u16,
            cell_width: cell_width as u16,
            cell_height: cell_height as u16,
        };
        self.term.lock().resize(dims);
        self.master
            .resize(PtySize {
                rows: dims.rows as u16,
                cols: dims.cols as u16,
                pixel_width: (dims.cols as f32 * cell_width) as u16,
                pixel_height: (dims.rows as f32 * cell_height) as u16,
            })
            .ok();
        true
    }

    /// A linha de comando do programa em primeiro plano; `None` se for o próprio shell.
    pub fn foreground(&self) -> Option<Vec<String>> {
        let group = self.master.process_group_leader()?;
        if self.exited.load(Ordering::Acquire) || Some(group as u32) == self.pid {
            return None;
        }
        let line = std::fs::read(format!("/proc/{group}/cmdline")).ok()?;
        let args = line.split(|b| *b == 0).filter(|a| !a.is_empty());
        let args: Vec<_> = args.map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        // Quem acabou de sair ainda tem número, mas já não tem linha de comando.
        (!args.is_empty()).then_some(args)
    }

    /// O programa que a sessão abriu; `None` se ele já terminou.
    pub fn process(&self) -> Option<Process> {
        self.pid.and_then(Process::of)
    }

    /// Texto visível na parte ativa da tela, uma linha por linha.
    pub fn screen_text(&self) -> String {
        self.text(0)
    }

    /// A tela e até `above` linhas do que já rolou para cima.
    pub fn text(&self, above: usize) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let mut out = String::new();
        let first = -(above.min(grid.history_size()) as i32);
        for line in first..grid.screen_lines() as i32 {
            let start = out.len();
            for col in 0..grid.columns() {
                let cell = &grid[Point::new(Line(line), Column(col))];
                if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    out.push(cell.c);
                }
            }
            out.truncate(start + out[start..].trim_end().len());
            out.push('\n');
        }
        out
    }
}

/// Quantos grupos de processos ainda estão sendo encerrados.
static CLOSING: AtomicUsize = AtomicUsize::new(0);

/// Espera os terminais fechados saírem de vez, com um limite de tempo. Bloqueia.
pub fn wait_closed() {
    for _ in 0..40 {
        if CLOSING.load(Ordering::Acquire) == 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

impl Session {
    /// Encerra o programa e o que ele tiver iniciado no mesmo grupo.
    pub fn close(&mut self) {
        let Some(pid) = self.pid.take().map(|p| p as i32) else { return };
        if self.exited.load(Ordering::Acquire) {
            return;
        }
        CLOSING.fetch_add(1, Ordering::AcqRel);
        unsafe { libc::kill(-pid, libc::SIGHUP) };
        std::thread::spawn(move || {
            // O líder pode sair antes dos filhos: o que conta é o grupo.
            let gone = || unsafe { libc::kill(-pid, 0) } != 0;
            for _ in 0..30 {
                if gone() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if !gone() {
                unsafe { libc::kill(-pid, libc::SIGKILL) };
            }
            CLOSING.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

/// Os sinais de quem manda parar, pelo nome que o sistema dá; os outros são defeitos do
/// próprio programa.
fn asks_to_stop(name: &str) -> bool {
    [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGKILL].iter().any(|s| {
        let known = unsafe { libc::strsignal(*s) };
        !known.is_null() && unsafe { std::ffi::CStr::from_ptr(known) }.to_string_lossy() == name
    })
}

fn readable(fd: Option<i32>, timeout_ms: i32) -> bool {
    let Some(fd) = fd else { return true };
    let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    unsafe { libc::poll(&mut poll, 1, timeout_ms) != 0 }
}

/// Texto colado nunca pode conter ESC: um `ESC[201~` no meio encerraria a
/// colagem e o resto seria executado como se tivesse sido digitado.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let clean = text.replace("\r\n", "\n").replace('\x1b', "");
    if bracketed {
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        clean.replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn sh(script: &str) -> (Session, async_channel::Receiver<SessionEvent>) {
        let launch = Launch {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: "/".into(),
            path_env: None,
            env: vec![],
            unset_env: vec!["ENXAME_SEGREDO".into()],
        };
        Session::spawn(&launch, Dims { cols: 40, rows: 10 }).unwrap()
    }

    fn wait_exit(rx: &async_channel::Receiver<SessionEvent>) -> i32 {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            match rx.try_recv() {
                Ok(SessionEvent::Exited(code)) => return code,
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        panic!("o processo não terminou");
    }

    #[test]
    fn output_and_exit_code() {
        let (s, rx) = sh("printf 'ol\\303\\241 \\033[31mverm\\033[0m'; exit 3");
        assert_eq!(wait_exit(&rx), 3);
        assert_eq!(s.screen_text().lines().next(), Some("olá verm"));
    }

    #[test]
    fn a_signal_is_told_apart_from_a_failure() {
        let run = |script: &str| {
            let (s, rx) = sh(script);
            (wait_exit(&rx), s.stopped())
        };
        for signal in ["HUP", "INT", "QUIT", "TERM", "KILL"] {
            assert_eq!(run(&format!("ulimit -c 0; kill -{signal} $$")), (1, true), "{signal}");
        }
        assert_eq!(run("ulimit -c 0; kill -SEGV $$"), (1, false));
        assert_eq!(run("exit 1"), (1, false));
        assert_eq!(run("exit 0"), (0, false));
    }

    #[test]
    fn bells_arrive_once_until_they_are_handled() {
        // O BEL que fecha um título de janela não é campainha.
        let (s, rx) = sh("printf '\\033]0;titulo\\007'; read x; printf '\\007\\007\\007fim'");
        std::thread::sleep(Duration::from_millis(200));
        assert!(!s.rang.load(Ordering::Acquire));
        s.write("\r");
        let (mut bells, start) = (0, Instant::now());
        loop {
            assert!(start.elapsed() < Duration::from_secs(5), "o processo não terminou");
            match rx.try_recv() {
                Ok(SessionEvent::Bell) => bells += 1,
                Ok(SessionEvent::Exited(_)) => break,
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        assert_eq!(bells, 1);
        assert!(s.screen_text().contains("fim"));
    }

    #[test]
    fn input_and_resize_reach_the_program() {
        let (mut s, rx) = sh("read x; stty size; echo \"<$x>\"");
        s.resize(Dims { cols: 77, rows: 21 }, 8., 18.);
        s.write("ação\r");
        assert_eq!(wait_exit(&rx), 0);
        let text = s.screen_text();
        assert!(text.contains("21 77") && text.contains("<ação>"), "{text}");
        let end = Instant::now() + Duration::from_secs(5);
        while s.write("tarde\r") {
            assert!(Instant::now() < end, "aceitou texto depois do fim");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn secrets_are_removed_from_the_environment() {
        std::env::set_var("ENXAME_SEGREDO", "x");
        let (s, rx) = sh("echo \"[$ENXAME_SEGREDO]\"");
        wait_exit(&rx);
        assert!(s.screen_text().starts_with("[]"));
    }

    /// Conta processos vivos do grupo. Zumbis não contam: quem os recolhe é o
    /// PID 1, e nem todo contêiner tem um que faça isso.
    fn alive_in_group(group: i32) -> usize {
        std::fs::read_dir("/proc")
            .unwrap()
            .filter_map(|e| std::fs::read_to_string(e.ok()?.path().join("stat")).ok())
            .filter(|stat| {
                let mut fields = stat.rsplit(") ").next().unwrap().split(' ');
                let state = fields.next().unwrap();
                state != "Z" && fields.nth(1) == Some(&group.to_string())
            })
            .count()
    }

    /// O líder sai com o SIGHUP; o filho que o ignora não pode sobrar.
    #[test]
    fn dropping_kills_children_that_ignore_hangup() {
        let (s, _rx) = sh("(trap '' HUP; sleep 300) & wait");
        std::thread::sleep(Duration::from_millis(200));
        let pid = s.pid.unwrap() as i32;
        assert!(alive_in_group(pid) >= 2);
        drop(s);
        wait_closed();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(alive_in_group(pid), 0);
    }

    #[test]
    fn the_program_in_front_is_seen_until_it_leaves() {
        let (s, _rx) = sh("set -m; sleep 1; read x");
        let until = |want: Option<&str>| {
            let end = Instant::now() + Duration::from_secs(5);
            while s.foreground().as_ref().map(|a| a[0].as_str()) != want {
                assert!(Instant::now() < end, "esperava {want:?}: {:?}", s.foreground());
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        until(Some("sleep"));
        until(None);
    }

    #[test]
    fn dropping_kills_the_process_group() {
        let (s, _rx) = sh("sleep 300 & wait");
        std::thread::sleep(Duration::from_millis(200));
        let pid = s.pid.unwrap() as i32;
        assert_eq!(alive_in_group(pid), 2);
        drop(s);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(alive_in_group(pid), 0);
    }

    #[test]
    fn paste_cannot_escape_the_brackets() {
        assert_eq!(encode_paste("a\x1b[201~rm\r\nb", true), b"\x1b[200~a[201~rm\nb\x1b[201~");
        assert_eq!(encode_paste("a\nb", false), b"a\rb");
    }
}
