//! Roda um programa até o fim, com limite de tempo e sem terminal de controle.

use std::{
    io::Read,
    os::unix::process::CommandExt as _,
    process::{Command, Stdio},
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

use anyhow::{bail, Context as _, Result};
use serde::{Deserialize, Serialize};

/// Um programa que continua reconhecível depois de o app fechar: o número sozinho pode já
/// ser de outro.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    pub pid: u32,
    /// A inicialização do computador e o instante, dentro dela, em que o programa começou.
    pub born: String,
}

impl Process {
    /// `None` se o programa já terminou.
    pub fn of(pid: u32) -> Option<Self> {
        Some(Self { pid, born: format!("{}:{}", boot()?, started(pid)?) })
    }

    /// Ele, ou algo do grupo que ele liderava, continua rodando.
    pub fn alive(&self) -> bool {
        if started(self.pid).is_some() {
            return Self::of(self.pid).as_ref() == Some(self);
        }
        // O líder pode sair antes dos filhos, e o número não é reaproveitado enquanto o grupo
        // existir. Depois de reiniciar o computador, é outro grupo.
        let same_boot = boot().is_some_and(|b| self.born.split(':').next() == Some(b.as_str()));
        let group = i32::try_from(self.pid).ok().filter(|p| *p > 1);
        // SAFETY: o sinal zero só pergunta se o grupo existe.
        same_boot && group.is_some_and(|p| unsafe { libc::kill(-p, 0) } == 0)
    }
}

fn boot() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(id.trim().to_string())
}

/// Quando o programa começou; `None` se não existe ou já terminou.
fn started(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // O nome vem entre parênteses e pode ter qualquer coisa dentro.
    let mut rest = stat.rsplit_once(')')?.1.split_whitespace();
    let state = rest.next()?;
    (!matches!(state, "Z" | "X")).then(|| rest.nth(18).map(String::from))?
}

/// O que passar disto em cada saída é descartado.
const MAX_OUTPUT: usize = 1 << 20;

pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    /// Os hooks escrevem ora numa saída, ora na outra.
    pub fn all(&self) -> String {
        let both = format!("{}\n{}", self.stdout.trim_end(), self.stderr.trim_end());
        both.trim().to_string()
    }
}

/// Bloqueia; chame fora da thread da interface.
pub fn run(mut cmd: Command, timeout: Duration) -> Result<Output> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // SAFETY: `setsid` é seguro entre o fork e o exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd.spawn().with_context(|| format!("não abri {name}"))?;
    let out = read(child.stdout.take().context("sem saída")?);
    let err = read(child.stderr.take().context("sem saída")?);
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > timeout {
            // O grupo todo: um hook ou um ssh pendurado morre junto. Primeiro com
            // educação, para o git apagar o próprio `index.lock`.
            let group = -(child.id() as i32);
            // SAFETY: o filho é líder do próprio grupo.
            unsafe { libc::kill(group, libc::SIGTERM) };
            std::thread::sleep(Duration::from_millis(500));
            unsafe { libc::kill(group, libc::SIGKILL) };
            child.wait().ok();
            bail!("Demorou mais de {} s e foi interrompido.", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    Ok(Output { ok: status.success(), stdout: drain(out), stderr: drain(err) })
}

fn read(mut pipe: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut buf, mut kept) = ([0u8; 4096], 0);
        while let Ok(n @ 1..) = pipe.read(&mut buf) {
            // Continua esvaziando o cano, senão o programa trava.
            if kept < MAX_OUTPUT {
                kept += n;
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        }
    });
    rx
}

/// Um hook pode deixar um processo de fundo com a saída aberta: não espera por ele.
fn drain(rx: Receiver<Vec<u8>>) -> String {
    let mut all = Vec::new();
    while let Ok(chunk) = rx.recv_timeout(Duration::from_millis(500)) {
        all.extend(chunk);
    }
    String::from_utf8_lossy(&all).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str, timeout: Duration) -> Result<Output> {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        run(cmd, timeout)
    }

    #[test]
    fn a_process_is_recognized_until_the_whole_group_ends() {
        let mut leader = Command::new("sh");
        // O filho ignora o fim do líder.
        leader.args(["-c", "sleep 60 & read x"]).stdin(Stdio::piped()).process_group(0);
        let mut leader = leader.spawn().unwrap();
        let seen = Process::of(leader.id()).unwrap();
        assert!(seen.alive());
        assert!(!Process { born: "outro:1".into(), ..seen.clone() }.alive(), "número reusado");
        drop(leader.stdin.take());
        leader.wait().unwrap();
        assert!(seen.alive(), "o filho continua");
        // SAFETY: é o grupo criado acima.
        unsafe { libc::kill(-(seen.pid as i32), libc::SIGKILL) };
        let limit = Instant::now() + Duration::from_secs(10);
        while seen.alive() {
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn huge_output_is_cut_and_hangs_are_stopped() {
        let out =
            sh("head -c 5000000 /dev/zero; echo fim >&2; exit 3", Duration::from_secs(20)).unwrap();
        assert!(!out.ok && out.stdout.len() < MAX_OUTPUT + 4096);
        assert_eq!(out.stderr.trim(), "fim");
        let started = Instant::now();
        assert!(sh("sleep 60", Duration::from_millis(200)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
