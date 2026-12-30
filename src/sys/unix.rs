use std::{
    ffi::OsStr,
    fs::{DirBuilder, File, Metadata, OpenOptions},
    io::Read as _,
    os::{
        fd::AsRawFd as _,
        unix::{
            ffi::OsStrExt as _,
            fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _},
            process::CommandExt as _,
        },
    },
    path::{Path, PathBuf},
    process::Command,
};

/// O que separa as pastas do PATH.
pub const PATH_SEPARATOR: char = ':';
/// Extensões que não fazem parte do nome de um programa.
pub const RUNNABLE: &[&str] = &[];

/// O ambiente já vem pronto da sessão da pessoa.
pub fn prepare_environment() {}

pub fn shell() -> String {
    std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or("/bin/bash".into())
}

/// O arquivo existe e pode ser executado.
pub fn runnable(path: &Path) -> Option<PathBuf> {
    let found = path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    found.then(|| path.to_path_buf())
}

/// Como abrir o programa num terminal.
pub fn launch(program: &str, args: &[String], _path: Option<&str>) -> (String, Vec<String>) {
    (program.into(), args.to_vec())
}

pub fn canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    path.canonicalize()
}

/// Um caminho escrito como o shell dos agentes espera.
pub fn shell_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Abrir pelo sistema poderia executar o arquivo em vez de mostrá-lo.
pub fn opening_runs(file: &Path) -> std::io::Result<bool> {
    let executable = std::fs::metadata(file)?.permissions().mode() & 0o111 != 0;
    Ok(executable || file.extension().is_some_and(|e| e == "desktop"))
}

pub fn make_executable(path: &Path) -> std::io::Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

// ---- processos ----

/// Sessão própria: sem terminal de controle e líder do próprio grupo.
pub fn isolate(cmd: &mut Command) {
    // SAFETY: `setsid` é seguro entre o fork e o exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

/// Grupo próprio, para não receber os sinais do nosso.
pub fn detach(cmd: &mut Command) {
    cmd.process_group(0);
}

fn signal(leader: u32, signal: i32) -> bool {
    // Zero e um atingiriam o nosso grupo ou todos os processos.
    match i32::try_from(leader) {
        // SAFETY: só envia um sinal.
        Ok(pid) if pid > 1 => unsafe { libc::kill(-pid, signal) == 0 },
        _ => false,
    }
}

/// Pede ao grupo que ele lidera para terminar.
pub fn ask_to_end(leader: u32) {
    signal(leader, libc::SIGTERM);
}

/// Avisa o grupo que o terminal dele fechou.
pub fn hang_up(leader: u32) {
    signal(leader, libc::SIGHUP);
}

/// Encerra o grupo sem perguntar.
pub fn kill(leader: u32) {
    signal(leader, libc::SIGKILL);
}

/// Ainda há alguém no grupo.
pub fn group_alive(leader: u32) -> bool {
    signal(leader, 0)
}

/// O que distingue esta inicialização do computador das outras.
pub fn boot() -> Option<String> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some(id.trim().to_string())
}

/// Quando o programa começou; `None` se não existe ou já terminou.
pub fn started(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // O nome vem entre parênteses e pode ter qualquer coisa dentro.
    let mut rest = stat.rsplit_once(')')?.1.split_whitespace();
    let state = rest.next()?;
    (!matches!(state, "Z" | "X")).then(|| rest.nth(18).map(String::from))?
}

/// A linha de comando de quem está à frente no terminal; `None` se for o próprio shell.
pub fn foreground(
    master: &(dyn portable_pty::MasterPty + Send),
    shell: Option<u32>,
) -> Option<Vec<String>> {
    let group = master.process_group_leader()?;
    if Some(group as u32) == shell {
        return None;
    }
    let line = std::fs::read(format!("/proc/{group}/cmdline")).ok()?;
    let args = line.split(|b| *b == 0).filter(|a| !a.is_empty());
    let args: Vec<_> = args.map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    // Quem acabou de sair ainda tem número, mas já não tem linha de comando.
    (!args.is_empty()).then_some(args)
}

/// Os sinais de quem manda parar, pelo nome que o sistema dá; os outros são defeitos do
/// próprio programa.
pub fn asks_to_stop(name: &str) -> bool {
    [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGKILL].iter().any(|s| {
        let known = unsafe { libc::strsignal(*s) };
        !known.is_null() && unsafe { std::ffi::CStr::from_ptr(known) }.to_string_lossy() == name
    })
}

/// O shell soma 128 ao número do sinal que encerrou um filho.
pub fn interrupted(code: i32) -> bool {
    [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGKILL, libc::SIGTERM]
        .contains(&(code - 128))
}

/// Espera a saída de um terminal ter o que ler.
pub struct Waiter(Option<i32>);

impl Waiter {
    pub fn new(master: &(dyn portable_pty::MasterPty + Send)) -> Self {
        Self(master.as_raw_fd())
    }

    pub fn readable(&self, timeout_ms: i32) -> bool {
        let Some(fd) = self.0 else { return true };
        let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        unsafe { libc::poll(&mut poll, 1, timeout_ms) != 0 }
    }
}

// ---- arquivos ----

/// Abre para leitura sem seguir um link e sem esperar por um FIFO. Quem chama ainda
/// precisa conferir se é um arquivo comum.
pub fn open_plain(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}

/// Cria um arquivo que só a pessoa lê. Falha se já houver algo ali.
pub fn create_private(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

/// Uma pasta aberta: trocá-la por um link depois disso não muda nada.
pub struct Folder(File);

impl Folder {
    pub fn open(path: &Path) -> std::io::Result<Self> {
        OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(path).map(Self)
    }

    /// Entra numa pasta filha, que não pode ser um link.
    pub fn enter(&self, name: &str) -> std::io::Result<Self> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(self.at(name))
            .map(Self)
    }

    /// Cria uma pasta filha que só a pessoa abre.
    pub fn create(&self, name: &str) -> std::io::Result<()> {
        DirBuilder::new().mode(0o700).create(self.at(name))
    }

    /// Um caminho dentro dela.
    pub fn at(&self, name: &str) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd())).join(name)
    }
}

/// O que muda no arquivo quando alguém escreve nele. O `ctime` não dá para falsificar.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    place: (u64, u64),
    size: u64,
    mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    pub fn of(m: &Metadata) -> Self {
        Self {
            place: (m.dev(), m.ino()),
            size: m.size(),
            mode: m.mode(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }

    pub fn executable(&self) -> bool {
        self.mode & 0o100 != 0
    }

    /// Mexido agora há pouco, poderia mudar de novo sem mudar de data.
    pub fn settled(&self) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        now - self.modified.0.max(self.changed.0) > 2
    }
}

/// O caminho que o git escreveu, byte a byte.
pub fn path_from_git(bytes: &[u8]) -> PathBuf {
    OsStr::from_bytes(bytes).into()
}

// ---- outros ----

pub fn random(bytes: &mut [u8]) -> std::io::Result<()> {
    File::open("/dev/urandom")?.read_exact(bytes)
}

pub fn local_time(epoch: i64) -> Option<libc::tm> {
    // SAFETY: `tm` é só dados, e `localtime_r` escreve apenas no que recebe.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        (!libc::localtime_r(&(epoch as libc::time_t), &mut tm).is_null()).then_some(tm)
    }
}
