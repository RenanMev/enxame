//! Pedidos e respostas em arquivos, dentro da pasta em que o agente trabalha. Um socket
//! seria mais simples, mas o isolamento do Codex e o do Claude Code não deixam conectar;
//! escrever na própria pasta, todos deixam.
//!
//! O app roda fora do isolamento e lê uma pasta que o agente controla. Por isso nunca
//! segue links: senão um agente isolado faria o app escrever em outro lugar.

use std::{
    fs::{DirBuilder, File, OpenOptions},
    io::{ErrorKind, Read as _, Write as _},
    os::{
        fd::AsRawFd as _,
        unix::fs::{DirBuilderExt as _, OpenOptionsExt as _},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, Context as _, Result};

use super::{Reply, Request};
use crate::git;

/// Com ponto na frente: nenhuma cópia de trabalho recebe um nome assim.
const NAME: &str = ".controle";
const REQUEST: &str = "pedido";
const REPLY: &str = "resposta";
const EVENT: &str = "evento";
/// Um evento são quatro identificadores; isto sobra.
pub const MAX_EVENT: u64 = 4096;
const MAX_BYTES: u64 = 256 * 1024;
const MAX_PER_ROUND: usize = 20;
/// Quem pediu já desistiu.
const STALE: Duration = Duration::from_secs(60);
const LEFTOVER: Duration = Duration::from_secs(3600);

// ---- o lado do app ----

/// Não protege contra processos do mesmo usuário que leiam o pedido ou o ambiente.
pub fn new_pass() -> Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

/// Deixa a pasta pronta e devolve o caminho que vai para o terminal.
pub fn prepare(dir: &Path, task: i64) -> Result<PathBuf> {
    open(dir, task, true)?;
    Ok(git::worktrees_of(dir).join(NAME).join(task.to_string()))
}

/// Um caminho dentro de uma pasta já aberta: trocar a pasta por um link não muda nada.
fn at(folder: &File, name: &str) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", folder.as_raw_fd())).join(name)
}

fn open(dir: &Path, task: i64, create: bool) -> Result<File> {
    let mut folder = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(dir)?;
    for name in [".enxame", NAME, &task.to_string()] {
        let path = at(&folder, name);
        if create {
            match DirBuilder::new().mode(0o700).create(&path) {
                Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
                _ => {}
            }
        }
        folder = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        if create && name == NAME {
            ignore(&folder)?;
        }
    }
    Ok(folder)
}

fn ignore(folder: &File) -> Result<()> {
    let path = at(folder, ".gitignore");
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(mut file) => file.write_all(b"*\n")?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            // Uma regra diferente pode expor o passe ao git.
            if !git::ignores_all(&path)? {
                bail!(".enxame/.controle/.gitignore precisa conter * para ocultar os pedidos");
            }
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

/// Tira os pedidos novos da pasta. Cada um sai uma vez só.
pub fn take(dir: &Path, task: i64, pass: &str) -> Vec<(String, Result<Request>)> {
    // Um `git clean` do agente apaga a pasta; ela volta no próximo pedido.
    let Ok(folder) = open(dir, task, false) else { return vec![] };
    let Ok(entries) = std::fs::read_dir(at(&folder, "")) else { return vec![] };
    let mut out = vec![];
    for name in entries.flatten().filter_map(|e| e.file_name().into_string().ok()) {
        let path = at(&folder, &name);
        let age = std::fs::symlink_metadata(&path)
            .and_then(|m| m.modified())
            .map_or(Duration::ZERO, |t| t.elapsed().unwrap_or_default());
        if age > LEFTOVER {
            std::fs::remove_file(&path).ok();
            continue;
        }
        let Some(id) = name.strip_suffix(REQUEST).and_then(|n| n.strip_suffix('.')) else {
            continue;
        };
        if out.len() == MAX_PER_ROUND || !valid(id) {
            continue;
        }
        let request = read::<(String, Request)>(&path).and_then(|(given, request)| {
            if pass.is_empty() || given != pass {
                bail!("O passe não confere. Faça o pedido no terminal de origem.");
            }
            Ok(request)
        });
        // Sem conseguir apagar, o mesmo pedido seria feito de novo a cada ronda.
        if std::fs::remove_file(&path).is_ok() && age < STALE {
            out.push((id.to_string(), request));
        }
    }
    out
}

/// Os eventos dos hooks, do mais antigo para o mais novo. Cada um sai uma vez só; o grande
/// demais, o velho e o que não é um arquivo somem sem resposta.
pub fn events(dir: &Path, task: i64) -> Vec<Vec<u8>> {
    let Ok(folder) = open(dir, task, false) else { return vec![] };
    let Ok(entries) = std::fs::read_dir(at(&folder, "")) else { return vec![] };
    let mut names: Vec<_> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| Path::new(n).extension().is_some_and(|x| x == EVENT))
        .collect();
    names.sort();
    names.truncate(MAX_PER_ROUND);
    let mut out = vec![];
    for name in names {
        let path = at(&folder, &name);
        let age = std::fs::symlink_metadata(&path)
            .and_then(|m| m.modified())
            .map_or(Duration::ZERO, |t| t.elapsed().unwrap_or_default());
        let bytes = bytes(&path, MAX_EVENT);
        if std::fs::remove_file(&path).is_ok() && age < STALE {
            out.extend(bytes.ok());
        }
    }
    out
}

pub fn reply(dir: &Path, task: i64, id: &str, reply: &Reply) -> Result<()> {
    let folder = open(dir, task, false)?;
    write(&at(&folder, id), REPLY, &serde_json::to_vec(reply)?)
}

fn valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&bytes(path, MAX_BYTES)?).context("pedido inválido")
}

fn bytes(path: &Path, max: u64) -> Result<Vec<u8>> {
    // Sem esperar: um FIFO no lugar do arquivo travaria o app.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > max {
        bail!("pedido grande demais ou inválido");
    }
    let mut out = vec![];
    file.take(max).read_to_end(&mut out)?;
    Ok(out)
}

/// Escreve ao lado e renomeia: quem lê nunca vê um arquivo pela metade.
fn write(base: &Path, kind: &str, bytes: &[u8]) -> Result<()> {
    let tmp = base.with_extension("tmp");
    std::fs::remove_file(&tmp).ok();
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    file.write_all(bytes)?;
    drop(file);
    std::fs::rename(&tmp, base.with_extension(kind))?;
    Ok(())
}

// ---- o lado de quem pede ----

/// A pasta que o app deu a este terminal, aberta sem seguir links.
fn own(folder: &Path) -> Result<File> {
    // Um git clean pode ter apagado também a regra que oculta os pedidos.
    let dir = folder.ancestors().nth(3).context("pasta de controle inválida")?;
    let task = folder.file_name().and_then(|n| n.to_str()).context("terminal inválido")?;
    if folder != git::worktrees_of(dir).join(NAME).join(task) {
        bail!("pasta de controle inválida");
    }
    open(dir, task.parse()?, true)
}

/// Deixa um evento para o app, sem esperar nada dele.
pub fn tell(folder: &Path, bytes: &[u8]) -> Result<()> {
    if bytes.len() as u64 > MAX_EVENT {
        bail!("evento grande demais");
    }
    let folder = own(folder)?;
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    write(&at(&folder, &format!("{nanos:020}-{}", std::process::id())), EVENT, bytes)
}

/// Faz o pedido e espera a resposta. `None`: a pessoa ainda não decidiu até o prazo.
pub fn ask(
    folder: &Path,
    pass: &str,
    request: &Request,
    first: Duration,
    decision: Duration,
) -> Result<Option<Reply>> {
    let mut deadline = Instant::now() + first;
    let folder = own(folder)?;
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let base = at(&folder, &format!("{}-{nanos}", std::process::id()));
    write(&base, REQUEST, &serde_json::to_vec(&(pass, request))?)
        .context("não consegui escrever o pedido; o agente está em modo somente leitura?")?;
    let answer = base.with_extension(REPLY);
    let mut pending = false;
    while Instant::now() < deadline {
        if answer.exists() {
            match read(&answer)? {
                Reply::Pending if !pending => {
                    pending = true;
                    deadline = Instant::now() + decision;
                }
                Reply::Pending => {}
                reply => {
                    std::fs::remove_file(&answer).ok();
                    return Ok(Some(reply));
                }
            }
        }
        std::thread::sleep(
            Duration::from_millis(80).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
    if pending {
        return Ok(None);
    }
    // Só quem consegue remover o pedido ganha a corrida com take.
    if std::fs::remove_file(base.with_extension(REQUEST)).is_ok() {
        bail!("O Enxame não respondeu a tempo. Cancelei o pedido, nada foi feito.");
    }
    bail!("O resultado é incerto. Confira com `enxame listar` ou `enxame ler` antes de repetir.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::{symlink, FileTypeExt as _},
        process::Command,
    };

    const PASS: &str = "passe";
    const FIRST: Duration = Duration::from_secs(3);

    fn put(folder: &Path, name: &str, request: &Request) {
        std::fs::write(folder.join(name), serde_json::to_vec(&(PASS, request)).unwrap()).unwrap();
    }

    fn wait_request(folder: &Path) {
        let deadline = Instant::now() + FIRST;
        while !std::fs::read_dir(folder).is_ok_and(|mut entries| {
            entries.any(|e| e.is_ok_and(|e| e.path().extension().is_some_and(|ext| ext == REQUEST)))
        }) {
            assert!(Instant::now() < deadline, "o pedido não apareceu");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    #[test]
    fn a_request_is_answered_once_even_after_the_folder_is_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        git(p, &["init", "-q"]);
        let folder = prepare(p, 3).unwrap();
        git(p, &["clean", "-fdx"]);
        assert!(!folder.exists());
        let path = folder.clone();
        let asker =
            std::thread::spawn(move || ask(&path, PASS, &Request::List, FIRST, Duration::ZERO));
        wait_request(&folder);
        assert_eq!(git(p, &["status", "--porcelain", "-uall"]), "");
        let (id, request) = take(p, 3, PASS).pop().unwrap();
        assert_eq!(request.unwrap(), Request::List);
        assert!(take(p, 3, PASS).is_empty());
        reply(p, 3, &id, &Reply::Opened { terminal: 7 }).unwrap();
        assert_eq!(asker.join().unwrap().unwrap(), Some(Reply::Opened { terminal: 7 }));
    }

    #[test]
    fn another_terminals_pass_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let folder = prepare(dir.path(), 1).unwrap();
        let pass = new_pass().unwrap();
        assert_eq!(pass.len(), 32);
        assert!(pass.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(pass, new_pass().unwrap());
        put(&folder, "a.pedido", &Request::List);
        let (_, err) = take(dir.path(), 1, &pass).pop().unwrap();
        assert!(err.unwrap_err().to_string().contains("passe não confere"));
        assert!(take(dir.path(), 1, PASS).is_empty());
    }

    #[test]
    fn the_project_ignore_file_is_never_touched() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir(p.join(".enxame")).unwrap();
        let ignore = p.join(".enxame/.gitignore");
        std::fs::write(&ignore, "meu-arquivo").unwrap();
        prepare(p, 1).unwrap();
        assert_eq!(std::fs::read_to_string(&ignore).unwrap(), "meu-arquivo");
        std::fs::remove_file(&ignore).unwrap();
        fifo(&ignore);
        let folder = prepare(p, 2).unwrap();
        ask(&folder, PASS, &Request::List, Duration::ZERO, Duration::ZERO).unwrap_err();
        assert!(ignore.symlink_metadata().unwrap().file_type().is_fifo());
    }

    #[test]
    fn an_unsafe_ignore_file_does_not_expose_the_pass() {
        let dir = tempfile::tempdir().unwrap();
        let folder = prepare(dir.path(), 1).unwrap();
        let ignore = folder.parent().unwrap().join(".gitignore");
        std::fs::write(&ignore, "outra-regra").unwrap();
        let err = ask(&folder, PASS, &Request::List, Duration::ZERO, Duration::ZERO).unwrap_err();
        assert!(err.to_string().contains(".gitignore"));
        assert_eq!(std::fs::read_to_string(&ignore).unwrap(), "outra-regra");
        std::fs::remove_file(&ignore).unwrap();
        symlink(dir.path().join("fora"), &ignore).unwrap();
        assert!(prepare(dir.path(), 1).is_err());
        assert!(!dir.path().join("fora").exists());
        std::fs::remove_file(&ignore).unwrap();
        fifo(&ignore);
        assert!(prepare(dir.path(), 1).is_err());
        assert!(ignore.symlink_metadata().unwrap().file_type().is_fifo());
    }

    #[test]
    fn only_an_unclaimed_request_can_be_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let folder = prepare(dir.path(), 1).unwrap();
        let send = Request::Send { terminal: 2, text: "oi".into() };
        let err = ask(&folder, PASS, &send, Duration::ZERO, Duration::ZERO).unwrap_err();
        assert!(err.to_string().contains("nada foi feito"));
        assert!(take(dir.path(), 1, PASS).is_empty());

        let path = folder.clone();
        let asker = std::thread::spawn(move || {
            ask(&path, PASS, &send, Duration::from_millis(400), Duration::ZERO)
        });
        wait_request(&folder);
        assert!(take(dir.path(), 1, PASS).pop().unwrap().1.is_ok());
        let err = asker.join().unwrap().unwrap_err().to_string();
        assert!(
            err.contains("incerto") && err.contains("enxame listar") && err.contains("enxame ler")
        );
    }

    #[test]
    fn a_pending_answer_waits_for_the_person_and_then_gives_up() {
        let dir = tempfile::tempdir().unwrap();
        let folder = prepare(dir.path(), 1).unwrap();
        let path = folder.clone();
        let asker = std::thread::spawn(move || {
            ask(&path, PASS, &Request::List, FIRST, Duration::from_millis(50))
        });
        wait_request(&folder);
        let (id, _) = take(dir.path(), 1, PASS).pop().unwrap();
        reply(dir.path(), 1, &id, &Reply::Pending).unwrap();
        assert_eq!(asker.join().unwrap().unwrap(), None);
    }

    fn fifo(path: &Path) {
        let fifo = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    }

    #[test]
    fn links_never_lead_the_app_outside() {
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let folder = prepare(dir.path(), 1).unwrap();
        // A pasta inteira trocada por um link.
        std::fs::remove_dir(&folder).unwrap();
        symlink(outside.path(), &folder).unwrap();
        put(outside.path(), "a.pedido", &Request::List);
        assert!(take(dir.path(), 1, PASS).is_empty());
        assert!(reply(dir.path(), 1, "a", &Reply::Pending).is_err());
        assert!(prepare(dir.path(), 1).is_err());
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 1);

        // Só o arquivo do pedido, ou o da resposta.
        std::fs::remove_file(&folder).unwrap();
        prepare(dir.path(), 1).unwrap();
        let secret = outside.path().join("a.pedido");
        symlink(&secret, folder.join("b.pedido")).unwrap();
        assert!(take(dir.path(), 1, PASS).pop().unwrap().1.is_err());
        symlink(&secret, folder.join("c.resposta")).unwrap();
        symlink(&secret, folder.join("c.tmp")).unwrap();
        let before = std::fs::read(&secret).unwrap();
        reply(dir.path(), 1, "c", &Reply::Pending).unwrap();
        assert_eq!(std::fs::read(&secret).unwrap(), before);
    }

    #[test]
    fn odd_files_do_not_stall_or_repeat() {
        let dir = tempfile::tempdir().unwrap();
        let folder = prepare(dir.path(), 1).unwrap();
        fifo(&folder.join("f.pedido"));
        std::fs::write(folder.join("g.pedido"), vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        put(&folder, "nome ruim.pedido", &Request::List);
        put(&folder, "velho.pedido", &Request::List);
        let old = SystemTime::now() - STALE * 2;
        File::open(folder.join("velho.pedido")).unwrap().set_modified(old).unwrap();
        let got = take(dir.path(), 1, PASS);
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|(_, r)| r.is_err()));
        assert!(take(dir.path(), 1, PASS).is_empty());
    }
}
