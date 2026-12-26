//! Tudo passa pelo `git` do sistema: mesma configuração, hooks e assinatura que
//! a pessoa já usa. As funções bloqueiam; chame-as fora da thread da interface.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{anyhow, bail, Context as _, Result};

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.quotepath=false", "-c", "color.ui=false"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null());
    cmd
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = command(dir, args).output().context("o git não está instalado")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{}", err.trim().trim_start_matches("fatal: "));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn repo_root(path: &Path) -> Option<PathBuf> {
    git(path, &["rev-parse", "--show-toplevel"]).ok().map(|s| PathBuf::from(s.trim_end()))
}

pub fn head_commit(path: &Path) -> Result<String> {
    git(path, &["rev-parse", "--verify", "HEAD"])
        .map(|s| s.trim().to_string())
        .map_err(|_| anyhow!("o repositório ainda não tem commits; faça o primeiro e tente de novo"))
}

pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.to_lowercase().chars() {
        let c = match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        };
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
    if out.is_empty() { "tarefa".into() } else { out }
}

#[derive(Clone, Debug)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
    pub base_commit: String,
}

pub fn create_worktree(repo: &Path, parent: &Path, title: &str) -> Result<Worktree> {
    let base_commit = head_commit(repo)?;
    std::fs::create_dir_all(parent)?;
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
    git(repo, &["worktree", "add", "-b", &branch, "--", path_str, &base_commit])?;
    Ok(Worktree { path, branch, base_commit })
}

/// Remove a pasta do worktree. A branch, com os commits, sempre fica.
/// Sem `force`, o git recusa se houver algo não commitado.
pub fn remove_worktree(repo: &Path, path: &Path, force: bool) -> Result<()> {
    if !path.exists() {
        git(repo, &["worktree", "prune"])?;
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

/// Quantos arquivos seriam perdidos ao remover o worktree.
pub fn uncommitted_count(path: &Path) -> Result<usize> {
    let out = git(path, &["status", "--porcelain", "-z", "--untracked-files=all", "--no-renames"])?;
    Ok(out.split('\0').filter(|s| !s.is_empty()).count())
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
    let mut kinds = std::collections::HashMap::new();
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

const MAX_COUNTED: u64 = 2 * 1024 * 1024;

fn count_lines(path: &Path) -> (usize, bool) {
    let regular = std::fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_file() && m.len() <= MAX_COUNTED);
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
        vec!["diff", "--no-ext-diff", "--no-renames", base, "--", &change.path]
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

    #[test]
    fn slugs() {
        assert_eq!(slug("Corrigir AÇÃO do botão!"), "corrigir-acao-do-botao");
        assert_eq!(slug("--"), "tarefa");
        assert_eq!(slug("../../etc"), "etc");
        assert_eq!(slug("adicionar testes de integração ao módulo"), "adicionar-testes-de-integracao-ao");
        assert_eq!(slug(&"a".repeat(90)).len(), 36);
    }

    #[test]
    fn worktree_lifecycle_keeps_commits_and_protects_work() {
        let dir = repo();
        let (p, trees) = (dir.path().join("repo"), dir.path().join("trees"));
        assert!(create_worktree(&p, &trees, "x").unwrap_err().to_string().contains("commits"));
        commit(&p, "a.txt", "um\ndois\n");

        let w = create_worktree(&p, &trees, "Tarefa").unwrap();
        let w2 = create_worktree(&p, &trees, "Tarefa").unwrap();
        assert_eq!((w.branch.as_str(), w2.branch.as_str()), ("enxame/tarefa", "enxame/tarefa-2"));

        commit(&w.path, "b.txt", "novo\n");
        std::fs::write(w.path.join("a.txt"), "um\nDOIS\n").unwrap();
        std::fs::write(w.path.join("ção nova.txt"), "x\ny").unwrap();

        let c = changes(&w.path, &w.base_commit).unwrap();
        let got: Vec<_> =
            c.iter().map(|f| (f.path.as_str(), f.kind, f.added, f.removed)).collect();
        assert_eq!(got, vec![
            ("a.txt", ChangeKind::Modified, 1, 1),
            ("b.txt", ChangeKind::Added, 1, 0),
            ("ção nova.txt", ChangeKind::Untracked, 2, 0),
        ]);
        let d = file_diff(&w.path, &w.base_commit, &c[2]).unwrap();
        assert!(d.iter().any(|l| l.kind == LineKind::Added && l.text == "x"));

        assert_eq!(std::fs::read_to_string(p.join("a.txt")).unwrap(), "um\ndois\n");
        assert_eq!(uncommitted_count(&w.path).unwrap(), 2);
        assert!(remove_worktree(&p, &w.path, false).is_err(), "não pode perder trabalho");
        assert!(w.path.exists());
        remove_worktree(&p, &w.path, true).unwrap();
        assert!(!w.path.exists());
        git(&p, &["cat-file", "-e", "enxame/tarefa:b.txt"]).unwrap();
    }

    #[test]
    fn diff_line_numbers() {
        let d = parse_diff("--- a\n+++ b\n@@ -3,2 +3,2 @@ fn x()\n a\n-b\n+c\n");
        assert_eq!(d[0].text, "linha 3  fn x()");
        assert_eq!((d[2].kind, d[2].old, d[2].new), (LineKind::Removed, Some(4), None));
        assert_eq!((d[3].kind, d[3].old, d[3].new), (LineKind::Added, None, Some(4)));
    }
}
