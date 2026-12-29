//! Tudo passa pelo `git` do sistema: mesma configuração, hooks e assinatura que
//! a pessoa já usa. As funções bloqueiam; chame-as fora da thread da interface.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::OsStr,
    io::Read as _,
    os::unix::{
        ffi::OsStrExt as _,
        fs::{MetadataExt as _, OpenOptionsExt as _},
    },
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use anyhow::{anyhow, bail, Context as _, Result};
use sha2::{Digest as _, Sha256};

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.quotepath=false", "-c", "color.ui=false", "-c", "color.diff=false"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null());
    cmd
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    bytes(dir, args).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// A saída como veio: um nome de arquivo pode não ser UTF-8.
fn bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = command(dir, args).output().context("o git não está instalado")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{}", err.trim().trim_start_matches("fatal: "));
    }
    Ok(out.stdout)
}

pub fn repo_root(path: &Path) -> Option<PathBuf> {
    git(path, &["rev-parse", "--show-toplevel"])
        .ok()
        .map(|s| PathBuf::from(s.trim_end_matches('\n')))
}

/// De onde o repositório veio; `None` sem um remoto `origin`.
pub fn origin(repo: &Path) -> Option<String> {
    git(repo, &["remote", "get-url", "origin"]).ok().map(|s| s.trim_end_matches('\n').to_string())
}

pub fn head_commit(path: &Path) -> Result<String> {
    git(path, &["rev-parse", "--verify", "HEAD"]).map(|s| s.trim().to_string()).map_err(|_| {
        anyhow!("o repositório ainda não tem commits; faça o primeiro e tente de novo")
    })
}

pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in crate::text::fold(title).chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    // Corta em palavra inteira: vira nome de pasta e de branch.
    while out.len() > 36 {
        match out.rfind('-') {
            Some(at) => out.truncate(at),
            None => out.truncate(36),
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "tarefa".into()
    } else {
        out
    }
}

#[derive(Clone, Debug)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
    pub base_commit: String,
}

/// Onde ficam as cópias de trabalho de um projeto.
pub fn worktrees_of(project: &Path) -> PathBuf {
    project.join(".enxame")
}

/// Reconhece só a regra que o Enxame escreve, sem esperar por um FIFO.
pub fn ignores_all(path: &Path) -> std::io::Result<bool> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let mut rule = Vec::new();
    if file.metadata()?.is_file() {
        file.take(3).read_to_end(&mut rule)?;
    }
    Ok(rule == b"*\n" || rule == b"*")
}

/// Cria a pasta do Enxame, que ignora a si mesma sem mexer no `.gitignore` do projeto.
pub fn own_folder(dir: &Path) -> Result<PathBuf> {
    let folder = worktrees_of(dir);
    let ignore = folder.join(".gitignore");
    // Um repositório pode trazer um link que levaria a escrita para fora dele.
    for path in [&folder, &ignore] {
        if path.is_symlink() {
            bail!("{} é um link simbólico; apague-o para continuar", path.display());
        }
    }
    std::fs::create_dir_all(&folder)?;
    std::fs::write(ignore, "*\n")?;
    Ok(folder)
}

/// O projeto já não está no commit que a pessoa conferiu.
#[derive(Clone, Copy, Debug)]
pub struct BaseMoved;

impl std::fmt::Display for BaseMoved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("o projeto mudou de commit depois da conferência")
    }
}

impl std::error::Error for BaseMoved {}

/// Falha com `BaseMoved` se o projeto saiu do commit que a pessoa viu.
pub fn confirm_base(repo: &Path, base: &str) -> Result<()> {
    if head_commit(repo)? != base {
        return Err(BaseMoved.into());
    }
    Ok(())
}

/// A pessoa desistiu de uma criação que já tinha começado.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub fn check(&self) -> Result<()> {
        if self.is_set() {
            bail!("a criação foi cancelada");
        }
        Ok(())
    }
}

/// Uma cópia por título, todas do commit que a pessoa conferiu. Se ele já não é o
/// atual, recusa antes de criar qualquer coisa. Cancelada no meio, desfaz o que criou.
pub fn create_worktrees(
    repo: &Path,
    titles: &[String],
    base: &str,
    cancel: &Cancel,
) -> Result<Vec<Result<Worktree>>> {
    cancel.check()?;
    confirm_base(repo, base)?;
    let mut made = vec![];
    for title in titles {
        // Daqui em diante vale o commit confirmado, mesmo que o projeto ande.
        made.push(create_worktree_at(repo, title, base.into()));
        if let Err(e) = cancel.check() {
            undo_worktrees(repo, made.iter().flatten());
            return Err(e);
        }
    }
    Ok(made)
}

pub fn undo_worktrees<'a>(repo: &Path, trees: impl IntoIterator<Item = &'a Worktree>) {
    for tree in trees {
        undo_worktree(repo, &tree.path, &tree.branch);
    }
}

/// Cria a partir de um commit escolhido, sem conferir onde o projeto está.
pub fn create_worktree_at(repo: &Path, title: &str, base_commit: String) -> Result<Worktree> {
    // Quem perde a disputa pelo nome poderia desfazer a criação de quem ganhou.
    static CREATE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let _guard = CREATE.lock();
    let parent = own_folder(repo)?;
    let base = slug(title);
    let taken = |name: &str| {
        parent.join(name).exists()
            || git(repo, &["show-ref", "--verify", "--quiet", &format!("refs/heads/enxame/{name}")])
                .is_ok()
    };
    let name = std::iter::once(base.clone())
        .chain((2..).map(|n| format!("{base}-{n}")))
        .find(|n| !taken(n))
        .unwrap();
    let path = parent.join(&name);
    let branch = format!("enxame/{name}");
    let path_str = path.to_str().context("caminho com caracteres inválidos")?;
    if let Err(e) = git(repo, &["worktree", "add", "-b", &branch, "--", path_str, &base_commit]) {
        // Um hook que falha deixa a pasta e a branch prontas para trás.
        undo_worktree(repo, &path, &branch);
        return Err(e);
    }
    Ok(Worktree { path, branch, base_commit })
}

/// O commit de onde uma cópia partiria e o que está na pasta e não iria junto.
/// Guarda só nomes: nenhum arquivo é aberto.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub base: String,
    pub subject: String,
    /// `None` com o HEAD solto.
    pub branch: Option<String>,
    /// Arquivos do commit que a pasta mudou ou apagou.
    pub changed: Vec<String>,
    /// Arquivos que o commit não tem.
    pub new: Vec<String>,
    /// Pastas inteiras ignoradas saem agrupadas, como `node_modules/`.
    pub ignored: Vec<String>,
}

/// `None` quando o repositório ainda não tem commits.
pub fn preview(repo: &Path) -> Result<Option<Preview>> {
    // O commit e a lista saem da mesma leitura, então falam da mesma base.
    let status = git(
        repo,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
            "--no-renames",
        ],
    )?;
    let mut found = Preview::default();
    for entry in status.split_terminator('\0') {
        let Some((kind, rest)) = entry.split_once(' ') else { continue };
        // O caminho é sempre o último campo e pode ter espaços.
        let path = |fields: usize| rest.splitn(fields, ' ').nth(fields - 1).map(String::from);
        match kind {
            "#" => match rest.split_once(' ') {
                Some(("branch.oid", "(initial)")) => return Ok(None),
                Some(("branch.oid", id)) => found.base = id.into(),
                Some(("branch.head", name)) if name != "(detached)" => {
                    found.branch = Some(name.into())
                }
                _ => {}
            },
            "1" => {
                let added = rest.split(' ').next().is_some_and(|state| state.contains('A'));
                let list = if added { &mut found.new } else { &mut found.changed };
                list.extend(path(8));
            }
            "u" => found.changed.extend(path(10)),
            "?" => found.new.push(rest.into()),
            // As cópias do próprio Enxame não interessam a quem vai criar outra.
            "!" if !rest.starts_with(".enxame/") => found.ignored.push(rest.into()),
            _ => {}
        }
    }
    if found.base.is_empty() {
        bail!("o git não disse em que commit a pasta está");
    }
    found.new.sort();
    let subject = git(repo, &["log", "-1", "--no-show-signature", "--format=%s", &found.base])?;
    found.subject = subject.trim().into();
    Ok(Some(found))
}

/// Desfaz um worktree recém-criado, em que ninguém trabalhou.
pub fn undo_worktree(repo: &Path, path: &Path, branch: &str) {
    remove_worktree(repo, path, true).ok();
    git(repo, &["branch", "-D", "--", branch]).ok();
}

/// A branch em que a pasta está; `None` com o HEAD solto.
pub fn current_branch(dir: &Path) -> Option<String> {
    git(dir, &["symbolic-ref", "-q", "--short", "HEAD"]).ok().map(|s| s.trim().to_string())
}

/// Remove a pasta do worktree. As branches sempre ficam.
/// Sem `force`, o git recusa se houver algo não commitado.
pub fn remove_worktree(repo: &Path, path: &Path, force: bool) -> Result<()> {
    if !path.try_exists()? {
        // O projeto inteiro pode ter sido apagado; não há mais o que limpar.
        git(repo, &["worktree", "prune"]).ok();
        return Ok(());
    }
    let path_str = path.to_str().context("caminho com caracteres inválidos")?;
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.extend(["--", path_str]);
    git(repo, &args)?;
    Ok(())
}

/// O que some para sempre junto com a pasta de um worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Loss {
    /// Arquivos não commitados.
    pub files: usize,
    /// Commits que nenhuma branch ou tag alcança.
    pub commits: usize,
    /// Arquivos e pastas que o git ignora, como `.env` e `node_modules/`.
    pub ignored: Vec<String>,
}

impl Loss {
    pub fn add(&mut self, other: Loss) {
        self.files += other.files;
        self.commits += other.commits;
        self.ignored.extend(other.ignored);
        self.ignored.sort();
        self.ignored.dedup();
    }

    /// Trabalho perdido de verdade; o que é ignorado costuma ser refeito.
    pub fn is_work(&self) -> bool {
        self.files > 0 || self.commits > 0
    }

    pub fn is_empty(&self) -> bool {
        !self.is_work() && self.ignored.is_empty()
    }
}

pub fn loss(path: &Path) -> Result<Loss> {
    let trees = git(path, &["worktree", "list", "--porcelain", "-z"])?;
    let inside = |p: &&str| Path::new(p) != path && Path::new(p).starts_with(path);
    if let Some(tree) = trees.split('\0').filter_map(|l| l.strip_prefix("worktree ")).find(inside) {
        bail!("há outro worktree dentro dele, em {tree}; remova esse primeiro");
    }
    let loose = ["rev-list", "--count", "HEAD", "--not", "--branches", "--remotes", "--tags"];
    // O git agrupa outros arquivos ignorados junto com a caixa em `.enxame/`.
    const SKIP_CONTROL: &str = ":(exclude).enxame/.controle/";
    let status = git(
        path,
        &["status", "--porcelain", "-z", "--ignored", "--no-renames", "--", SKIP_CONTROL],
    )?;
    let mut ignored = vec![];
    for name in status.split('\0').filter_map(|l| l.strip_prefix("!! ")) {
        if name == ".enxame/" {
            // Os avisos de um fluxo podem dividir a pasta com arquivos da pessoa.
            let files = git(
                path,
                &[
                    "ls-files",
                    "--others",
                    "--ignored",
                    "--exclude-standard",
                    "-z",
                    "--",
                    ".enxame/",
                    SKIP_CONTROL,
                ],
            )?;
            ignored.extend(
                files.split_terminator('\0').filter(|f| !flow_file(path, f)).map(String::from),
            );
        } else if !flow_file(path, name) {
            ignored.push(name.to_string());
        }
    }
    Ok(Loss {
        files: uncommitted_count(path)?,
        commits: git(path, &loose)?.trim().parse()?,
        ignored,
    })
}

fn flow_file(path: &Path, name: &str) -> bool {
    if name == ".enxame/.gitignore" {
        return ignores_all(&path.join(name)).unwrap_or(false);
    }
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    name.strip_prefix(".enxame/avisar-").is_some_and(number)
        || name
            .strip_prefix(".enxame/aviso-")
            .and_then(|s| s.strip_suffix(".json"))
            .and_then(|s| s.split_once('-'))
            .is_some_and(|(step, round)| number(step) && number(round))
}

/// Se tudo que há na branch já está no que esta pasta tem em commit.
pub fn contains(dir: &Path, branch: &str) -> Result<bool> {
    let tip = git(dir, &["rev-parse", "--verify", &format!("refs/heads/{branch}")])?;
    let both = git(dir, &["merge-base", "HEAD", tip.trim()])?;
    Ok(both.trim() == tip.trim())
}

/// Se este commit faz parte do que a pasta tem agora.
pub fn has_commit(dir: &Path, commit: &str) -> bool {
    git(dir, &["merge-base", "--is-ancestor", commit, "HEAD"]).is_ok()
}

/// As cópias de trabalho do repositório que estão numa branch, com o nome dela.
pub fn worktrees(repo: &Path) -> Result<Vec<(PathBuf, String)>> {
    let out = git(repo, &["worktree", "list", "--porcelain", "-z"])?;
    let (mut all, mut dir) = (vec![], None);
    for line in out.split('\0') {
        if let Some(path) = line.strip_prefix("worktree ") {
            dir = Some(PathBuf::from(path));
        } else if let Some(branch) = line.strip_prefix("branch refs/heads/") {
            all.extend(dir.take().map(|d| (d, branch.to_string())));
        }
    }
    Ok(all)
}

pub fn uncommitted_count(path: &Path) -> Result<usize> {
    let out = git(path, &["status", "--porcelain", "-z", "--untracked-files=all", "--no-renames"])?;
    Ok(out.split('\0').filter(|s| !s.is_empty()).count())
}

/// Se os commits deste repositório têm autor definido. Sem isso, cada agente inventa um.
pub fn has_identity(repo: &Path) -> bool {
    let set = |key: &str, env: &str| {
        std::env::var_os(env).is_some_and(|v| !v.is_empty())
            || git(repo, &["config", key]).is_ok_and(|v| !v.trim().is_empty())
    };
    set("user.name", "GIT_AUTHOR_NAME") && set("user.email", "GIT_AUTHOR_EMAIL")
}

/// Vale só para este repositório.
pub fn set_identity(repo: &Path, name: &str, email: &str) -> Result<()> {
    git(repo, &["config", "--local", "user.name", name])?;
    git(repo, &["config", "--local", "user.email", email])?;
    Ok(())
}

/// Arquivos em conflito; vazio quando não há merge parado.
pub fn conflicts(dir: &Path) -> Result<Vec<String>> {
    let out = git(dir, &["diff", "--name-only", "--diff-filter=U", "-z"])?;
    Ok(out.split('\0').filter(|s| !s.is_empty()).map(String::from).collect())
}

fn merging(dir: &Path) -> bool {
    git(dir, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok()
}

/// Une a branch. Devolve os arquivos em conflito, com o merge aberto para alguém resolver.
pub fn merge(dir: &Path, branch: &str, message: &str) -> Result<Vec<String>> {
    // Um merge que já estava aberto é o que ficou no meio quando o app fechou.
    if !merging(dir) {
        let Err(error) = git(dir, &["merge", "--no-ff", "--no-edit", "-m", message, branch]) else {
            return Ok(vec![]);
        };
        if !merging(dir) {
            return Err(error);
        }
    }
    if git(dir, &["merge-base", "--is-ancestor", "MERGE_HEAD", branch]).is_err() {
        bail!("há outro merge aberto nesta pasta; termine ou cancele esse antes");
    }
    let files = conflicts(dir)?;
    if files.is_empty() {
        // Tudo resolvido, faltava só o commit.
        git(dir, &["commit", "--no-edit"])?;
    }
    Ok(files)
}

/// O que ainda falta para o conflito com `branch` estar mesmo resolvido.
pub fn merge_problem(dir: &Path, branch: &str) -> Result<Option<String>> {
    let open = conflicts(dir)?;
    if !open.is_empty() {
        return Ok(Some(format!("Ainda há conflito em: {}.", open.join(", "))));
    }
    if merging(dir) {
        return Ok(Some("O merge ainda está aberto. Termine com um commit.".into()));
    }
    if git(dir, &["merge-base", "--is-ancestor", branch, "HEAD"]).is_err() {
        return Ok(Some(format!("Os commits de {branch} não estão nesta branch. Refaça o merge.")));
    }
    // `diff --check` sai com erro quando acha algo, então lê a saída de qualquer jeito.
    let out = command(dir, &["diff", "--check", "HEAD^1", "HEAD"]).output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let marks: Vec<&str> = text
        .lines()
        .filter(|l| l.ends_with("leftover conflict marker"))
        .filter_map(|l| l.split(':').next())
        .collect();
    Ok(marks.first().map(|f| format!("Sobraram marcas de conflito em {f}.")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Untracked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub kind: ChangeKind,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
}

/// Tudo que mudou desde `base`: commits do agente, alterações em andamento e
/// arquivos novos.
pub fn changes(dir: &Path, base: &str) -> Result<Vec<FileChange>> {
    let status = git(dir, &["diff", "--name-status", "--no-renames", "-z", base, "--"])?;
    let mut kinds = HashMap::new();
    let mut fields = status.split('\0');
    while let (Some(kind), Some(path)) = (fields.next(), fields.next()) {
        let kind = match kind {
            "A" => ChangeKind::Added,
            "D" => ChangeKind::Deleted,
            _ => ChangeKind::Modified,
        };
        kinds.insert(path.to_string(), kind);
    }

    let mut files = Vec::new();
    let numstat = git(dir, &["diff", "--numstat", "--no-renames", "-z", base, "--"])?;
    for entry in numstat.split('\0').filter(|s| !s.is_empty()) {
        let mut parts = entry.splitn(3, '\t');
        let (Some(add), Some(del), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        files.push(FileChange {
            path: path.into(),
            kind: kinds.get(path).copied().unwrap_or(ChangeKind::Modified),
            added: add.parse().unwrap_or(0),
            removed: del.parse().unwrap_or(0),
            binary: add == "-",
        });
    }

    let root = repo_root(dir).unwrap_or_else(|| dir.to_path_buf());
    let untracked = git(&root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for path in untracked.split('\0').filter(|s| !s.is_empty()) {
        let (added, binary) = count_lines(&root.join(path));
        files.push(FileChange {
            path: path.into(),
            kind: ChangeKind::Untracked,
            added,
            removed: 0,
            binary,
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// O código que uma pasta tem agora: o ponto de comparação, já resolvido num commit, e o
/// resumo de tudo que é diferente dele. Ignorados pelo git não entram.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub base: String,
    pub hash: String,
}

/// Lê os arquivos mudados, sem escrever nada no repositório. Falha quando não dá para ter
/// certeza do conteúdo, como num submódulo com mudanças próprias.
pub fn version(dir: &Path, base: &str) -> Result<Version> {
    let root = repo_root(dir).context("esta pasta não usa git")?;
    let base = commit_of(&root, base)?;
    // As opções da pessoa não podem esconder uma mudança.
    let diff = |args: &[&str]| {
        let mut all = vec!["-c", "diff.autoRefreshIndex=true", "diff", "--no-renames"];
        all.extend(["--no-ext-diff", "--no-textconv", "--no-relative", "--ignore-submodules=none"]);
        all.extend(["--no-abbrev", "-z"]);
        all.extend(args);
        bytes(&root, &all)
    };
    let changed = diff(&["--name-only", &base, "--"])?;
    let new = bytes(&root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let mut paths: BTreeMap<&[u8], Option<&[u8]>> =
        names(&changed).chain(names(&new)).map(|p| (p, None)).collect();
    // Conteúdo que só existe no índice: difere do último commit e também do disco.
    let unstaged = diff(&["--name-only", "--"])?;
    let unstaged: HashSet<&[u8]> = names(&unstaged).collect();
    let staged = diff(&["--cached", "--raw", "HEAD", "--"])?;
    let mut fields = names(&staged);
    while let (Some(entry), Some(path)) = (fields.next(), fields.next()) {
        if unstaged.contains(path) {
            paths.insert(path, Some(entry));
        }
    }

    let mut all = Sha256::new();
    // Com o tamanho na frente, dois campos vizinhos nunca se confundem.
    let mut add = |field: &[u8]| {
        all.update((field.len() as u64).to_le_bytes());
        all.update(field);
    };
    for (path, index) in paths {
        // Um repositório aninhado vem com uma barra no fim.
        let name = path.strip_suffix(b"/").unwrap_or(path);
        add(name);
        add(&content(&root.join(OsStr::from_bytes(name)))?);
        add(index.unwrap_or_default());
    }
    Ok(Version { base, hash: hex(&all.finalize()) })
}

fn commit_of(dir: &Path, name: &str) -> Result<String> {
    let name = format!("{name}^{{commit}}");
    git(dir, &["rev-parse", "--verify", "--end-of-options", &name]).map(|s| s.trim().into())
}

fn names(list: &[u8]) -> impl Iterator<Item = &[u8]> {
    list.split(|b| *b == 0).filter(|p| !p.is_empty())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Tipo e resumo do que cada caminho tem no disco agora. Fica de fora o que não dá para ler.
pub fn fingerprints(dir: &Path, paths: &[String]) -> HashMap<String, Vec<u8>> {
    // Sem a pasta, tudo pareceria apagado, e dois apagados seriam iguais.
    if !dir.is_dir() {
        return HashMap::new();
    }
    let root = repo_root(dir).unwrap_or_else(|| dir.to_path_buf());
    paths.iter().filter_map(|p| Some((p.clone(), content(&root.join(p)).ok()?))).collect()
}

/// Tipo e resumo do que está no disco neste caminho.
fn content(path: &Path) -> Result<Vec<u8>> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if matches!(e.kind(), NotFound | NotADirectory) => return Ok(b"nada".to_vec()),
        Err(e) => return Err(e).with_context(|| format!("não li {}", path.display())),
    };
    let tagged = |tag: &[u8], body: &[u8]| [tag, body].concat();
    if meta.is_symlink() {
        return Ok(tagged(b"link ", std::fs::read_link(path)?.as_os_str().as_bytes()));
    }
    if meta.is_dir() {
        // Uma pasta no lugar de um arquivo: o que há nela já está na lista de novos.
        if !path.join(".git").exists() {
            return Ok(b"nada".to_vec());
        }
        let args = ["status", "--porcelain", "-z", "--untracked-files=all"];
        let dirty = git(path, &[&args[..], &["--ignore-submodules=none"]].concat())?;
        if !dirty.is_empty() {
            bail!("{} é outro repositório, com mudanças sem commit", path.display());
        }
        return Ok(tagged(b"repo ", head_commit(path)?.as_bytes()));
    }
    if !meta.is_file() {
        bail!("{} não é um arquivo comum", path.display());
    }
    let (executable, hash) = file_hash(path)?;
    Ok(tagged(if executable { b"exec " } else { b"arq " }, &hash))
}

/// O que muda no arquivo quando alguém escreve nele. O `ctime` não dá para falsificar.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    place: (u64, u64),
    size: u64,
    mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn of(m: &std::fs::Metadata) -> Self {
        Self {
            place: (m.dev(), m.ino()),
            size: m.size(),
            mode: m.mode(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }

    /// Mexido agora há pouco, poderia mudar de novo sem mudar de data.
    fn settled(&self) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        now - self.modified.0.max(self.changed.0) > 2
    }
}

/// Se é executável e o resumo dos bytes. O painel pergunta a cada poucos segundos: um
/// arquivo que ninguém tocou não é lido de novo.
fn file_hash(path: &Path) -> Result<(bool, [u8; 32])> {
    static SEEN: parking_lot::Mutex<BTreeMap<PathBuf, (Stamp, [u8; 32])>> =
        parking_lot::Mutex::new(BTreeMap::new());
    const MAX_SEEN: usize = 20_000;

    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("não li {}", path.display()))?;
    let stamp = Stamp::of(&file.metadata()?);
    let executable = stamp.mode & 0o100 != 0;
    if let Some((_, hash)) = SEEN.lock().get(path).filter(|(s, _)| *s == stamp) {
        return Ok((executable, *hash));
    }
    let settled = stamp.settled();
    let mut sum = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match file.read(&mut buf)? {
            0 => break,
            n => sum.update(&buf[..n]),
        }
    }
    let hash: [u8; 32] = sum.finalize().into();
    if settled && Stamp::of(&file.metadata()?) == stamp {
        let mut seen = SEEN.lock();
        if seen.len() >= MAX_SEEN {
            seen.clear();
        }
        seen.insert(path.into(), (stamp, hash));
    }
    Ok((executable, hash))
}

/// Só os trechos mudados desde `base`, sem contexto, para comparar tarefas.
pub fn bare_diff(dir: &Path, base: &str, paths: &[String]) -> Result<String> {
    let mut args = vec!["--literal-pathspecs", "diff", "-U0", "--no-renames", "--no-ext-diff"];
    args.extend(["--no-textconv", "--src-prefix=a/", "--dst-prefix=b/", base, "--"]);
    args.extend(paths.iter().map(String::as_str));
    git(dir, &args)
}

/// Se os commits de `dir` já estão em `other`, os arquivos que `dir` ainda não commitou.
pub fn joined(dir: &Path, other: &Path) -> Option<HashSet<String>> {
    let head = git(other, &["rev-parse", "HEAD"]).ok()?;
    git(dir, &["merge-base", "--is-ancestor", "HEAD", head.trim()]).ok()?;
    let args = ["status", "--porcelain", "-z", "--no-renames", "--untracked-files=all"];
    let status = git(dir, &args).ok()?;
    Some(status.split('\0').filter_map(|l| l.get(3..)).map(Into::into).collect())
}

const MAX_COUNTED: u64 = 2 * 1024 * 1024;

fn count_lines(path: &Path) -> (usize, bool) {
    let regular =
        std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_COUNTED);
    if !regular {
        return (0, true);
    }
    let Ok(data) = std::fs::read(path) else { return (0, true) };
    if data.iter().take(8000).any(|b| *b == 0) {
        return (0, true);
    }
    let partial = data.last().is_some_and(|b| *b != b'\n') as usize;
    (data.iter().filter(|b| **b == b'\n').count() + partial, false)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Hunk,
    Context,
    Added,
    Removed,
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

const MAX_DIFF_LINES: usize = 20_000;

pub fn file_diff(dir: &Path, base: &str, change: &FileChange) -> Result<Vec<DiffLine>> {
    if change.binary {
        return Ok(vec![note("Arquivo binário ou grande demais para mostrar.")]);
    }
    let root = repo_root(dir).unwrap_or_else(|| dir.to_path_buf());
    let args: Vec<&str> = if change.kind == ChangeKind::Untracked {
        vec!["diff", "--no-ext-diff", "--no-index", "--", "/dev/null", &change.path]
    } else {
        vec![
            "--literal-pathspecs",
            "diff",
            "--no-ext-diff",
            "--no-renames",
            base,
            "--",
            &change.path,
        ]
    };
    let out = command(&root, &args).output()?;
    // `--no-index` devolve 1 quando há diferença.
    if !matches!(out.status.code(), Some(0 | 1)) {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(parse_diff(&String::from_utf8_lossy(&out.stdout)))
}

fn note(text: &str) -> DiffLine {
    DiffLine { kind: LineKind::Note, old: None, new: None, text: text.into() }
}

pub fn parse_diff(text: &str) -> Vec<DiffLine> {
    let mut lines = Vec::new();
    let (mut old, mut new, mut in_hunk) = (0u32, 0u32, false);
    for raw in text.lines() {
        if lines.len() >= MAX_DIFF_LINES {
            lines.push(note("Diff cortado aqui: o arquivo tem alterações demais."));
            break;
        }
        if raw.starts_with("@@ ") {
            let mut parts = raw.split(' ').skip(1);
            let start = |s: Option<&str>| {
                s.and_then(|s| s[1..].split(',').next()?.parse().ok()).unwrap_or(0)
            };
            old = start(parts.next());
            new = start(parts.next());
            in_hunk = true;
            let context = raw.splitn(3, "@@").nth(2).unwrap_or("").trim();
            lines.push(DiffLine {
                kind: LineKind::Hunk,
                old: None,
                new: None,
                text: format!("linha {}  {}", new.max(1), context).trim_end().into(),
            });
            continue;
        }
        if !in_hunk {
            continue;
        }
        let body = raw.get(1..).unwrap_or("").replace('\t', "    ");
        let (kind, o, n) = match raw.as_bytes().first() {
            Some(b'+') => (LineKind::Added, None, Some(new)),
            Some(b'-') => (LineKind::Removed, Some(old), None),
            Some(b'\\') => {
                lines.push(note("Sem quebra de linha no fim do arquivo"));
                continue;
            }
            _ => (LineKind::Context, Some(old), Some(new)),
        };
        old += o.is_some() as u32;
        new += n.is_some() as u32;
        lines.push(DiffLine { kind, old: o, new: n, text: body });
    }
    if lines.is_empty() {
        lines.push(note("Só o modo ou os metadados do arquivo mudaram."));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("repo");
        std::fs::create_dir(&p).unwrap();
        git(&p, &["init", "-q", "-b", "main"]).unwrap();
        git(&p, &["config", "user.email", "t@example.com"]).unwrap();
        git(&p, &["config", "user.name", "t"]).unwrap();
        git(&p, &["config", "commit.gpgsign", "false"]).unwrap();
        dir
    }

    fn commit(p: &Path, file: &str, body: &str) {
        std::fs::write(p.join(file), body).unwrap();
        git(p, &["add", "-A"]).unwrap();
        git(p, &["commit", "-qm", "c"]).unwrap();
    }

    fn at_head(p: &Path, title: &str) -> Result<Worktree> {
        create_worktree_at(p, title, head_commit(p)?)
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Corrigir AÇÃO do botão!"), "corrigir-acao-do-botao");
        assert_eq!(slug("--"), "tarefa");
        assert_eq!(slug("../../etc"), "etc");
        assert_eq!(
            slug("adicionar testes de integração ao módulo"),
            "adicionar-testes-de-integracao-ao"
        );
        assert_eq!(slug(&"a".repeat(90)).len(), 36);
    }

    #[test]
    fn preview_lists_what_stays_out_without_reading_it() {
        let dir = repo();
        let p = dir.path().join("repo");
        assert_eq!(preview(&p).unwrap(), None, "sem commit não há base");
        std::fs::write(p.join(".gitignore"), ".env\nnode_modules/\n").unwrap();
        for name in ["staged", "unstaged", "os dois", "apagado", "ação.txt"] {
            std::fs::write(p.join(name), "um\n").unwrap();
        }
        commit(&p, "a.txt", "um\n");
        let clean = preview(&p).unwrap().unwrap();
        let base = head_commit(&p).unwrap();
        let expected = Preview {
            base: base.clone(),
            subject: "c".into(),
            branch: Some("main".into()),
            ..Default::default()
        };
        assert_eq!(clean, expected);

        std::fs::write(p.join("staged"), "dois\n").unwrap();
        std::fs::write(p.join("os dois"), "dois\n").unwrap();
        std::fs::write(p.join("novo staged"), "x\n").unwrap();
        git(&p, &["add", "-A"]).unwrap();
        std::fs::write(p.join("os dois"), "três\n").unwrap();
        std::fs::write(p.join("unstaged"), "dois\n").unwrap();
        std::fs::write(p.join("ação.txt"), "dois\n").unwrap();
        std::fs::remove_file(p.join("apagado")).unwrap();
        std::fs::create_dir_all(p.join("pasta nova")).unwrap();
        std::fs::write(p.join("pasta nova/é novo.txt"), "x\n").unwrap();
        std::fs::write(p.join(".env"), "CHAVE=segredo-do-env\n").unwrap();
        std::fs::write(p.join("pasta nova/.env"), "CHAVE=segredo-do-env\n").unwrap();
        std::fs::create_dir(p.join("node_modules")).unwrap();
        std::fs::write(p.join("node_modules/x.js"), "x").unwrap();
        own_folder(&p).unwrap();

        let status = || git(&p, &["status", "--porcelain"]).unwrap();
        let before = status();
        let mut dirty = preview(&p).unwrap().unwrap();
        assert_eq!(status(), before);
        assert!(!format!("{dirty:?}").contains("segredo-do-env"));
        dirty.changed.sort();
        dirty.ignored.sort();
        assert_eq!(dirty.base, base);
        assert_eq!(dirty.changed, ["apagado", "ação.txt", "os dois", "staged", "unstaged"]);
        assert_eq!(dirty.new, ["novo staged", "pasta nova/é novo.txt"]);
        assert_eq!(dirty.ignored, [".env", "node_modules/", "pasta nova/.env"]);

        git(&p, &["checkout", "-q", "--detach"]).unwrap();
        assert_eq!(preview(&p).unwrap().unwrap().branch, None);
    }

    #[test]
    fn preview_shows_conflicted_files_as_changed() {
        let dir = repo();
        let p = dir.path().join("repo");
        commit(&p, "um nome.txt", "um\n");
        git(&p, &["switch", "-q", "-c", "outra"]).unwrap();
        commit(&p, "um nome.txt", "dois\n");
        git(&p, &["switch", "-q", "main"]).unwrap();
        commit(&p, "um nome.txt", "três\n");
        assert_eq!(merge(&p, "outra", "junta").unwrap(), ["um nome.txt"]);
        assert_eq!(preview(&p).unwrap().unwrap().changed, ["um nome.txt"]);
    }

    #[test]
    fn copies_only_start_from_the_confirmed_commit() {
        let dir = repo();
        let p = dir.path().join("repo");
        commit(&p, "a.txt", "um\n");
        let seen = preview(&p).unwrap().unwrap();
        commit(&p, "a.txt", "dois\n");
        let titles = ["um".to_string(), "dois".to_string()];
        let refused = create_worktrees(&p, &titles, &seen.base, &Cancel::default()).unwrap_err();
        assert!(refused.is::<BaseMoved>(), "{refused:#}");
        assert!(!worktrees_of(&p).exists());
        assert_eq!(git(&p, &["branch", "--list", "enxame/*"]).unwrap(), "");

        std::fs::write(p.join("a.txt"), "só na pasta\n").unwrap();
        let seen = preview(&p).unwrap().unwrap();
        assert_eq!(seen.changed, ["a.txt"]);
        let made = create_worktrees(&p, &titles, &seen.base, &Cancel::default()).unwrap();
        assert_eq!(made.len(), 2);
        for tree in made.into_iter().map(Result::unwrap) {
            assert_eq!(head_commit(&tree.path).unwrap(), seen.base);
            assert_eq!(tree.base_commit, seen.base);
            assert_eq!(std::fs::read_to_string(tree.path.join("a.txt")).unwrap(), "dois\n");
        }
        assert_eq!(std::fs::read_to_string(p.join("a.txt")).unwrap(), "só na pasta\n");
    }

    #[test]
    fn cancelling_leaves_no_branch_or_folder() {
        let dir = repo();
        let p = dir.path().join("repo");
        std::fs::write(p.join(".gitignore"), ".env\n").unwrap();
        commit(&p, "a.txt", "um\n");
        std::fs::write(p.join("a.txt"), "dois\n").unwrap();
        std::fs::write(p.join("um novo.txt"), "x\n").unwrap();
        std::fs::write(p.join(".env"), "x\n").unwrap();
        let state = || {
            let status = git(&p, &["status", "--porcelain"]).unwrap();
            let trees = git(&p, &["worktree", "list", "--porcelain"]).unwrap();
            (status, trees, git(&p, &["branch", "--list"]).unwrap())
        };
        let before = state();
        let base = preview(&p).unwrap().unwrap().base;
        let titles = ["um".to_string(), "dois".to_string()];

        let cancel = Cancel::default();
        cancel.set();
        assert!(create_worktrees(&p, &titles, &base, &cancel).is_err());
        assert_eq!(state(), before);
        assert!(!worktrees_of(&p).exists());

        // Com a primeira cópia já feita: o hook avisa e espera pelo cancelamento.
        let (ready, go) = (dir.path().join("pronto"), dir.path().join("siga"));
        let hook = p.join(".git/hooks/post-checkout");
        let script = format!(
            "#!/bin/sh\ntouch '{}'\nwhile [ ! -e '{}' ]; do sleep 0.02; done\n",
            ready.display(),
            go.display()
        );
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        // Escrito por outro processo: um fork de outro teste não segura o arquivo aberto.
        let write = "printf %s \"$1\" > \"$2\" && chmod +x \"$2\"";
        let wrote = Command::new("sh").args(["-c", write, "sh", &script]).arg(&hook).status();
        assert!(wrote.unwrap().success());
        let cancel = Cancel::default();
        std::thread::scope(|scope| {
            let job = scope.spawn(|| create_worktrees(&p, &titles, &base, &cancel));
            while !ready.exists() && !job.is_finished() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let was_there = worktrees_of(&p).join("um").exists();
            cancel.set();
            std::fs::write(&go, "").unwrap();
            assert!(job.join().unwrap().is_err());
            assert!(was_there, "o cancelamento tem de chegar com a cópia já criada");
        });
        assert_eq!(state(), before);
        assert!(!worktrees_of(&p).join("um").exists() && !worktrees_of(&p).join("dois").exists());
    }

    #[test]
    fn joined_after_the_merge_and_not_before() {
        let dir = repo();
        let p = dir.path().join("repo");
        commit(&p, "a.txt", "um\n");
        let base = head_commit(&p).unwrap();
        let [a, b] = ["a", "b"].map(|n| create_worktree_at(&p, n, base.clone()).unwrap());
        commit(&a.path, "a.txt", "dois\n");
        commit(&b.path, "b.txt", "outro\n");
        assert_eq!(joined(&a.path, &b.path), None);
        assert!(!contains(&b.path, &a.branch).unwrap());
        git(&b.path, &["merge", "-q", "--no-edit", &a.branch]).unwrap();
        assert_eq!(joined(&a.path, &b.path), Some(HashSet::new()));
        assert!(contains(&b.path, &a.branch).unwrap());
        assert!(contains(&b.path, "enxame/nao-existe").is_err());
        assert_eq!(joined(&b.path, &a.path), None);
        std::fs::write(a.path.join("a.txt"), "três\n").unwrap();
        assert_eq!(joined(&a.path, &b.path), Some(HashSet::from(["a.txt".into()])));
    }

    #[test]
    fn simultaneous_worktrees_get_distinct_names() {
        let dir = repo();
        let p = dir.path().join("repo");
        commit(&p, "a.txt", "um\n");
        let start = std::sync::Barrier::new(4);
        let base = head_commit(&p).unwrap();
        let mut trees = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        create_worktree_at(&p, "Tarefa", base.clone()).unwrap()
                    })
                })
                .collect();
            jobs.into_iter().map(|j| j.join().unwrap()).collect::<Vec<_>>()
        });
        trees.sort_by(|a, b| a.branch.cmp(&b.branch));
        for (tree, name) in trees.iter().zip(["tarefa", "tarefa-2", "tarefa-3", "tarefa-4"]) {
            assert_eq!(tree.path, p.join(".enxame").join(name));
            assert_eq!(tree.branch, format!("enxame/{name}"));
            assert_eq!(current_branch(&tree.path).as_ref(), Some(&tree.branch));
        }
    }

    #[test]
    fn loss_reports_other_ignored_files_beside_control_and_flow_files() {
        let dir = repo();
        let p = dir.path().join("repo");
        commit(&p, "a.txt", "um\n");
        let folder = crate::control::mailbox::prepare(&p, 1).unwrap();
        std::fs::write(folder.join("a.pedido"), "x").unwrap();
        assert!(loss(&p).unwrap().is_empty());
        let own = own_folder(&p).unwrap();
        std::fs::write(own.join("avisar-1"), "x").unwrap();
        std::fs::write(own.join("aviso-1-2.json"), "x").unwrap();
        assert!(loss(&p).unwrap().is_empty());
        std::fs::write(own.join(".env"), "x").unwrap();
        std::fs::write(own.join("avisar-1.bak"), "x").unwrap();
        assert_eq!(loss(&p).unwrap().ignored, [".enxame/.env", ".enxame/avisar-1.bak"]);
        std::fs::write(own.join(".gitignore"), "*\n# pessoal\n").unwrap();
        assert!(loss(&p).unwrap().ignored.contains(&".enxame/.gitignore".into()));
    }

    #[test]
    fn worktree_lifecycle_keeps_commits_and_protects_work() {
        let dir = repo();
        let p = dir.path().join("repo");
        assert!(at_head(&p, "x").unwrap_err().to_string().contains("commits"));
        commit(&p, "a.txt", "um\ndois\n");

        let w = at_head(&p, "Tarefa").unwrap();
        let w2 = at_head(&p, "Tarefa").unwrap();
        assert_eq!((w.branch.as_str(), w2.branch.as_str()), ("enxame/tarefa", "enxame/tarefa-2"));
        assert_eq!(w.path, p.join(".enxame/tarefa"));
        assert_eq!(uncommitted_count(&p).unwrap(), 0, "as cópias não sujam o projeto");

        commit(&w.path, "b.txt", "novo\n");
        std::fs::write(w.path.join("a.txt"), "um\nDOIS\n").unwrap();
        std::fs::write(w.path.join("ção nova.txt"), "x\ny").unwrap();

        let c = changes(&w.path, &w.base_commit).unwrap();
        let got: Vec<_> = c.iter().map(|f| (f.path.as_str(), f.kind, f.added, f.removed)).collect();
        assert_eq!(
            got,
            vec![
                ("a.txt", ChangeKind::Modified, 1, 1),
                ("b.txt", ChangeKind::Added, 1, 0),
                ("ção nova.txt", ChangeKind::Untracked, 2, 0),
            ]
        );
        let d = file_diff(&w.path, &w.base_commit, &c[2]).unwrap();
        assert!(d.iter().any(|l| l.kind == LineKind::Added && l.text == "x"));

        assert_eq!(std::fs::read_to_string(p.join("a.txt")).unwrap(), "um\ndois\n");
        assert_eq!(uncommitted_count(&w.path).unwrap(), 2);

        std::fs::write(w2.path.join(".gitignore"), ".env\n.gitignore\n").unwrap();
        std::fs::write(w2.path.join(".env"), "x").unwrap();
        git(&w2.path, &["checkout", "-q", "--detach"]).unwrap();
        git(&w2.path, &["commit", "-q", "--allow-empty", "-m", "solto"]).unwrap();
        let lost = loss(&w2.path).unwrap();
        assert_eq!((lost.files, lost.commits), (0, 1));
        assert_eq!(lost.ignored, [".env", ".gitignore"]);
        assert!(loss(&p).unwrap_err().to_string().contains("outro worktree"));
        assert!(remove_worktree(&p, &w.path, false).is_err(), "não pode perder trabalho");
        assert!(w.path.exists());
        remove_worktree(&p, &w.path, true).unwrap();
        assert!(!w.path.exists());
        git(&p, &["cat-file", "-e", "enxame/tarefa:b.txt"]).unwrap();
    }

    #[test]
    fn merging_lanes_stops_on_conflict_until_it_is_really_solved() {
        let dir = repo();
        let p = dir.path().join("repo");
        commit(&p, "a.txt", "um\n");
        let root = at_head(&p, "frete").unwrap();
        let lane = |n: u32| {
            let at = head_commit(&root.path).unwrap();
            create_worktree_at(&p, &format!("frete caminho {n}"), at).unwrap()
        };
        let (one, two, three) = (lane(1), lane(2), lane(3));
        assert_eq!(one.branch, "enxame/frete-caminho-1");
        commit(&one.path, "a.txt", "primeiro\n");
        commit(&two.path, "b.txt", "outro arquivo\n");
        commit(&three.path, "a.txt", "terceiro\n");

        assert!(merge(&root.path, &one.branch, "junta 1").unwrap().is_empty());
        assert!(merge(&root.path, &two.branch, "junta 2").unwrap().is_empty());
        assert_eq!(merge(&root.path, &three.branch, "junta 3").unwrap(), ["a.txt"]);
        assert_eq!(
            merge(&root.path, &three.branch, "junta 3").unwrap(),
            ["a.txt"],
            "continua aberto"
        );
        let problem = || merge_problem(&root.path, &three.branch).unwrap();
        assert!(problem().unwrap().contains("a.txt"));

        // Commit com as marcas dentro não engana.
        git(&root.path, &["add", "-A"]).unwrap();
        assert!(problem().unwrap().contains("commit"));
        git(&root.path, &["commit", "-qm", "ops"]).unwrap();
        assert!(problem().unwrap().contains("marcas"));
        commit(&root.path, "a.txt", "primeiro e terceiro\n");
        git(&root.path, &["reset", "-q", "--soft", "HEAD~1"]).unwrap();
        git(&root.path, &["commit", "-q", "--amend", "-m", "certo"]).unwrap();
        assert_eq!(problem(), None);
        assert!(root.path.join("b.txt").exists());

        // Desistir do merge também não conta como resolvido.
        let four = lane(4);
        commit(&four.path, "a.txt", "quarto\n");
        commit(&root.path, "a.txt", "raiz\n");
        assert!(!merge(&root.path, &four.branch, "junta 4").unwrap().is_empty());
        git(&root.path, &["merge", "--abort"]).unwrap();
        assert!(merge_problem(&root.path, &four.branch).unwrap().unwrap().contains("Refaça"));
    }

    #[test]
    fn version_follows_every_kind_of_change() {
        let dir = repo();
        let p = dir.path().join("repo");
        std::fs::write(p.join(".gitignore"), "alvo/\n.env\n").unwrap();
        std::fs::write(p.join("b.txt"), "um\n").unwrap();
        commit(&p, "a.txt", "um\n");
        let base = head_commit(&p).unwrap();
        let now = || version(&p, &base).unwrap();
        let write = |name: &str, body: &str| std::fs::write(p.join(name), body).unwrap();
        let clean = now();
        assert_eq!((clean.base.as_str(), &clean), (base.as_str(), &version(&p, "HEAD").unwrap()));

        // Mesmo HEAD, mesma contagem de linhas e mesmo tamanho.
        write("a.txt", "AA\n");
        let unstaged = now();
        let counts = changes(&p, &base).unwrap();
        write("a.txt", "BB\n");
        assert_eq!(changes(&p, &base).unwrap(), counts);
        let other = now();
        assert!(clean != unstaged && unstaged != other);

        // Guardar no índice, ou num commit, o mesmo conteúdo não muda o que foi testado.
        git(&p, &["add", "-A"]).unwrap();
        assert_eq!(now(), other);
        // Agora só o índice muda; o disco fica como estava.
        write("a.txt", "CC\n");
        git(&p, &["add", "-A"]).unwrap();
        write("a.txt", "BB\n");
        let index_only = now();
        assert_ne!(index_only, other);
        write("a.txt", "DD\n");
        git(&p, &["add", "-A"]).unwrap();
        write("a.txt", "BB\n");
        assert!(now() != index_only && now() != other);
        // O índice difere mesmo com o disco igual ao commit.
        write("a.txt", "um\n");
        assert_ne!(now(), clean);
        git(&p, &["add", "-A"]).unwrap();
        assert_eq!(now(), clean);

        write("novo.txt", "x\n");
        let new = now();
        write("novo.txt", "y\n");
        assert!(new != clean && now() != new);
        let tested = now();
        git(&p, &["add", "-A"]).unwrap();
        assert_eq!(now(), tested);
        git(&p, &["commit", "-qm", "c"]).unwrap();
        assert_eq!(now(), tested, "a base da cópia é fixa");
        assert_ne!(version(&p, "HEAD").unwrap().base, base, "sem cópia, a base anda");

        // Dependências e ignorados ficam fora.
        std::fs::create_dir(p.join("alvo")).unwrap();
        write("alvo/x", "x");
        write(".env", "x");
        assert_eq!(now(), tested);

        std::fs::remove_file(p.join("b.txt")).unwrap();
        let deleted = now();
        assert_ne!(deleted, tested);
        std::os::unix::fs::symlink("a.txt", p.join("b.txt")).unwrap();
        let link = now();
        std::fs::remove_file(p.join("b.txt")).unwrap();
        std::os::unix::fs::symlink("novo.txt", p.join("b.txt")).unwrap();
        assert!(link != deleted && now() != link);

        let before = now();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(p.join("a.txt"), mode).unwrap();
        assert_ne!(now(), before);
    }

    #[test]
    fn version_reads_odd_names_from_any_folder_and_writes_nothing() {
        let dir = repo();
        let p = dir.path().join("repo");
        std::fs::create_dir(p.join("sub")).unwrap();
        commit(&p, "sub/a.txt", "um\n");
        git(&p, &["config", "diff.relative", "true"]).unwrap();
        let odd = p.join(OsStr::from_bytes(b"quebra\nde \xff linha"));
        std::fs::write(&odd, "um").unwrap();
        std::fs::write(p.join("fora.txt"), "um").unwrap();
        git(&p, &["add", "fora.txt"]).unwrap();
        let count = || git(&p, &["count-objects", "-v"]).unwrap();
        let (index, objects) = (std::fs::read(p.join(".git/index")).unwrap(), count());
        let first = version(&p.join("sub"), "HEAD").unwrap();
        assert_eq!(first, version(&p, "HEAD").unwrap());
        std::fs::write(&odd, "dois").unwrap();
        let second = version(&p.join("sub"), "HEAD").unwrap();
        assert_ne!(first, second);
        std::fs::write(p.join("fora.txt"), "dois").unwrap();
        assert_ne!(second, version(&p.join("sub"), "HEAD").unwrap());
        assert_eq!((std::fs::read(p.join(".git/index")).unwrap(), count()), (index, objects));
    }

    #[test]
    fn version_refuses_what_it_cannot_see_through() {
        let dir = repo();
        let p = dir.path().join("repo");
        assert!(version(&p, "HEAD").is_err(), "sem commit");
        assert!(version(dir.path(), "HEAD").is_err(), "sem git");
        commit(&p, "a.txt", "um\n");
        let clean = version(&p, "HEAD").unwrap();
        let inner = p.join("dentro");
        std::fs::create_dir(&inner).unwrap();
        git(&inner, &["init", "-q", "-b", "main"]).unwrap();
        for (key, value) in [("user.email", "t@example.com"), ("user.name", "t")] {
            git(&inner, &["config", key, value]).unwrap();
        }
        git(&inner, &["config", "commit.gpgsign", "false"]).unwrap();
        commit(&inner, "x.txt", "um\n");
        let one = version(&p, "HEAD").unwrap();
        assert_ne!(one, clean);
        std::fs::write(inner.join("x.txt"), "dois\n").unwrap();
        assert!(version(&p, "HEAD").unwrap_err().to_string().contains("outro repositório"));
        commit(&inner, "x.txt", "dois\n");
        assert_ne!(version(&p, "HEAD").unwrap(), one);
    }

    #[test]
    fn diff_line_numbers() {
        let d = parse_diff("--- a\n+++ b\n@@ -3,2 +3,2 @@ fn x()\n a\n-b\n+c\n");
        assert_eq!(d[0].text, "linha 3  fn x()");
        assert_eq!((d[2].kind, d[2].old, d[2].new), (LineKind::Removed, Some(4), None));
        assert_eq!((d[3].kind, d[3].old, d[3].new), (LineKind::Added, None, Some(4)));
    }
}
