//! No Windows o shell é o Git Bash: vem com o Git, que o app já exige, e roda os mesmos
//! preparos e comandos dos outros sistemas.

use std::{
    fs::{File, Metadata, OpenOptions},
    os::windows::{
        fs::{MetadataExt as _, OpenOptionsExt as _},
        process::CommandExt as _,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            GetProcessTimes, OpenProcess, WaitForSingleObject, CREATE_NEW_PROCESS_GROUP,
            CREATE_NO_WINDOW, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        },
    },
};

/// O que separa as pastas do PATH.
pub const PATH_SEPARATOR: char = ';';
/// Extensões que não fazem parte do nome de um programa.
pub const RUNNABLE: &[&str] = &["exe", "cmd", "bat", "com"];

/// O Windows não define o idioma do jeito que o bash espera, e sem ele os acentos saem
/// embaralhados. Chame antes de criar qualquer thread.
pub fn prepare_environment() {
    // Vazia, para o bash, é o mesmo que não definida.
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if !["LC_ALL", "LC_CTYPE", "LANG"].into_iter().any(set) {
        std::env::set_var("LANG", "C.UTF-8");
    }
}

/// O Git Bash. O `bash` do System32 abriria o WSL, que enxerga outras pastas.
pub fn shell() -> String {
    static SHELL: OnceLock<String> = OnceLock::new();
    let found = SHELL.get_or_init(|| {
        let path = std::env::var("PATH").unwrap_or_default();
        let mut roots: Vec<PathBuf> = std::env::split_paths(&path)
            .filter(|dir| dir.join("git.exe").is_file())
            // `Git\cmd`, `Git\bin` ou `Git\mingw64\bin`.
            .flat_map(|dir| dir.ancestors().skip(1).take(2).map(PathBuf::from).collect::<Vec<_>>())
            .collect();
        for (name, rest) in
            [("ProgramFiles", "Git"), ("ProgramW6432", "Git"), ("LOCALAPPDATA", "Programs/Git")]
        {
            roots.extend(std::env::var_os(name).map(|base| PathBuf::from(base).join(rest)));
        }
        let bash = roots.iter().map(|r| r.join("bin").join("bash.exe")).find(|b| b.is_file());
        bash.map_or("powershell.exe".into(), |b| b.to_string_lossy().into_owned())
    });
    found.clone()
}

/// O arquivo, com a extensão que faltar, se der para executar.
pub fn runnable(path: &Path) -> Option<PathBuf> {
    let has = |p: &Path| {
        let end = p.extension().and_then(|e| e.to_str()).unwrap_or("");
        RUNNABLE.iter().any(|r| r.eq_ignore_ascii_case(end)) && p.is_file()
    };
    if has(path) {
        return Some(path.into());
    }
    RUNNABLE.iter().find_map(|end| {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{end}"));
        Some(PathBuf::from(name)).filter(|p| has(p))
    })
}

/// Como abrir o programa num terminal. Os agentes instalados pelo npm são um `.cmd`, que
/// cortaria um pedido na primeira quebra de linha; o script ao lado dele não corta.
pub fn launch(program: &str, args: &[String], path: Option<&str>) -> (String, Vec<String>) {
    let own = std::env::var("PATH").unwrap_or_default();
    let found = crate::harness::find_program(program, path.unwrap_or(&own));
    let Some(found) = found else { return (program.into(), args.to_vec()) };
    let batch = found
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    let script = found.with_extension("");
    if batch && script.is_file() && shell().ends_with("bash.exe") {
        let mut all = vec![shell_path(&script)];
        all.extend_from_slice(args);
        return (shell(), all);
    }
    (found.to_string_lossy().into_owned(), args.to_vec())
}

/// Sem o prefixo `\\?\`, que o git e outros programas não entendem.
pub fn canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    let full = path.canonicalize()?;
    let short = full.to_str().and_then(|p| p.strip_prefix(r"\\?\")).filter(|p| {
        // `C:\…`; um caminho de rede precisa continuar como está.
        p.as_bytes().get(1) == Some(&b':')
    });
    Ok(short.map_or_else(|| full.clone(), PathBuf::from))
}

/// Um caminho escrito como o shell dos agentes espera: com `/`, serve sem aspas no bash e
/// no PowerShell.
pub fn shell_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Abrir pelo sistema poderia executar o arquivo em vez de mostrá-lo. São extensões demais
/// para listar as perigosas; aqui ficam só as que com certeza não rodam nada.
pub fn opening_runs(file: &Path) -> std::io::Result<bool> {
    const SAFE: &[&str] = &[
        "txt", "md", "json", "toml", "yaml", "yml", "csv", "log", "png", "jpg", "jpeg", "gif",
        "webp", "pdf",
    ];
    let end = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    Ok(!SAFE.iter().any(|s| s.eq_ignore_ascii_case(end)))
}

/// O Git Bash roda o script pela primeira linha dele. Para o PowerShell e o cmd, um `.cmd` de
/// mesmo nome o entrega ao bash.
pub fn make_executable(path: &Path) -> std::io::Result<()> {
    let mut batch = path.as_os_str().to_owned();
    batch.push(".cmd");
    std::fs::remove_file(&batch).ok();
    std::fs::write(&batch, format!("@\"{}\" \"%~dpn0\" %*\r\n", shell()))
}

// ---- processos ----

/// Sem janela de console e fora do nosso grupo.
pub fn isolate(cmd: &mut Command) {
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
}

pub fn detach(cmd: &mut Command) {
    isolate(cmd);
}

/// Não há um pedido educado que todo programa de console atenda.
pub fn ask_to_end(leader: u32) {
    kill(leader);
}

/// Não espera: é chamado pela interface.
pub fn hang_up(leader: u32) {
    end(leader).spawn().ok();
}

/// Encerra o programa e tudo o que ele abriu.
pub fn kill(leader: u32) {
    end(leader).status().ok();
}

fn end(leader: u32) -> Command {
    let mut cmd = Command::new("taskkill");
    cmd.args(["/T", "/F", "/PID", &leader.to_string()]);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    isolate(&mut cmd);
    cmd
}

pub fn group_alive(leader: u32) -> bool {
    started(leader).is_some()
}

/// A data de início já é única entre inicializações.
pub fn boot() -> Option<String> {
    Some("windows".into())
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: só existe com um identificador válido, fechado uma vez.
        unsafe { CloseHandle(self.0) };
    }
}

/// Quando o programa começou; `None` se não existe ou já terminou.
pub fn started(pid: u32) -> Option<String> {
    // SAFETY: as estruturas são só dados e vivem durante as chamadas.
    unsafe {
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let raw = OpenProcess(access, 0, pid);
        if raw.is_null() {
            return None;
        }
        let process = Handle(raw);
        if WaitForSingleObject(process.0, 0) != WAIT_TIMEOUT {
            return None;
        }
        let mut times: [FILETIME; 4] = std::mem::zeroed();
        let [born, ended, kernel, user] = &mut times;
        if GetProcessTimes(process.0, born, ended, kernel, user) == 0 {
            return None;
        }
        Some(((u64::from(born.dwHighDateTime) << 32) | u64::from(born.dwLowDateTime)).to_string())
    }
}

/// Número, pai e nome de cada programa aberto.
fn processes() -> Vec<(u32, u32, String)> {
    let mut all = vec![];
    // SAFETY: `dwSize` diz o tamanho da estrutura que o sistema preenche.
    unsafe {
        let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if raw == INVALID_HANDLE_VALUE {
            return all;
        }
        let list = Handle(raw);
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(list.0, &mut entry) != 0;
        while more {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            all.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
            more = Process32NextW(list.0, &mut entry) != 0;
        }
    }
    all
}

/// O programa mais próximo do shell que não seja outro shell. O Windows não diz quem está
/// à frente nem deixa ler a linha de comando, então só vem o nome.
pub fn foreground(
    _master: &(dyn portable_pty::MasterPty + Send),
    shell: Option<u32>,
) -> Option<Vec<String>> {
    let all = processes();
    let mut level = vec![shell?];
    // O número de um programa que terminou pode voltar como filho de si mesmo.
    for _ in 0..8 {
        let children: Vec<_> =
            all.iter().filter(|(pid, up, _)| level.contains(up) && !level.contains(pid)).collect();
        let program = children.iter().map(|(_, _, name)| super::program_name(Path::new(name)));
        let mut other = program.filter(|n| !["bash", "sh", "conhost", "OpenConsole"].contains(n));
        if let Some(name) = other.next() {
            return Some(vec![name.to_lowercase()]);
        }
        level = children.iter().map(|(pid, ..)| *pid).collect();
    }
    None
}

pub fn asks_to_stop(_name: &str) -> bool {
    false
}

/// `STATUS_CONTROL_C_EXIT`, ou a conta que o bash faz com o sinal.
pub fn interrupted(code: i32) -> bool {
    code == 0xC000_013A_u32 as i32 || [1, 2, 3, 9, 15].contains(&(code - 128))
}

/// Sem como perguntar se há o que ler, um quadro sincronizado é mostrado assim que chega:
/// pode piscar, mas nunca congela a tela.
pub struct Waiter;

impl Waiter {
    pub fn new(_master: &(dyn portable_pty::MasterPty + Send)) -> Self {
        Self
    }

    pub fn readable(&self, _timeout_ms: i32) -> bool {
        false
    }
}

// ---- arquivos ----

fn is_link(meta: &Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Abre para leitura sem seguir um link. Quem chama ainda precisa conferir se é um
/// arquivo comum.
pub fn open_plain(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)
}

/// Cria um arquivo com as permissões da pasta. Falha se já houver algo ali, até um link.
pub fn create_private(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// Uma pasta aberta sem deixar que a apaguem ou renomeiem: enquanto isto existir, o caminho
/// dela, e o das que estão acima, não pode virar um link para outro lugar.
pub struct Folder {
    path: PathBuf,
    _held: File,
}

impl Folder {
    fn hold(path: PathBuf, flags: u32) -> std::io::Result<Self> {
        let held = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | flags)
            .open(&path)?;
        let meta = held.metadata()?;
        if is_link(&meta) || !meta.is_dir() {
            return Err(std::io::ErrorKind::NotADirectory.into());
        }
        Ok(Self { path, _held: held })
    }

    pub fn open(path: &Path) -> std::io::Result<Self> {
        // A pasta escolhida pela pessoa pode ser um link; dali para baixo, não.
        Self::hold(canonicalize(path)?, 0)
    }

    pub fn enter(&self, name: &str) -> std::io::Result<Self> {
        Self::hold(self.path.join(name), FILE_FLAG_OPEN_REPARSE_POINT)
    }

    pub fn create(&self, name: &str) -> std::io::Result<()> {
        std::fs::create_dir(self.path.join(name))
    }

    pub fn at(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    size: u64,
    modified: u64,
}

impl Stamp {
    pub fn of(m: &Metadata) -> Self {
        Self { size: m.file_size(), modified: m.last_write_time() }
    }

    pub fn executable(&self) -> bool {
        false
    }

    /// Qualquer programa pode voltar a data de um arquivo, então ele é sempre lido de novo.
    pub fn settled(&self) -> bool {
        false
    }
}

pub fn path_from_git(bytes: &[u8]) -> PathBuf {
    String::from_utf8_lossy(bytes).into_owned().into()
}

// ---- outros ----

pub fn random(bytes: &mut [u8]) -> std::io::Result<()> {
    getrandom::fill(bytes).map_err(|e| std::io::Error::other(e.to_string()))
}

pub fn local_time(epoch: i64) -> Option<libc::tm> {
    // SAFETY: `tm` é só dados, e `localtime_s` escreve apenas no que recebe.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        (libc::localtime_s(&mut tm, &(epoch as libc::time_t)) == 0).then_some(tm)
    }
}
