//! Quem mais mexe nos mesmos arquivos. Lógica pura: recebe o que cada tarefa mudou.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};

use crate::git::{ChangeKind, FileChange};

/// Trecho da base em coordenadas dobradas: a linha `n` vale `2n` e o vão depois dela,
/// `2n + 1`. Assim uma inserção também ocupa um lugar.
pub type Span = (u32, u32);

pub type Spans = HashMap<String, Vec<Span>>;

/// O resumo do conteúdo de cada arquivo, como está no disco.
pub type Prints = HashMap<String, Vec<u8>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    // A ordem é a de citar: o mais sério primeiro.
    /// Mesma base e trechos que se sobrepõem.
    Lines,
    /// Mesma base, e um dos lados criou, apagou, renomeou ou tem um binário: não há
    /// linhas para separar.
    Whole,
    /// Só se sabe que o caminho é o mesmo: bases diferentes ou trechos não lidos.
    Unknown,
    /// Mesma base e linhas separadas.
    Apart,
    /// O conteúdo é o mesmo dos dois lados.
    Same,
}

impl Level {
    /// Pede atenção: as duas mudanças disputam o mesmo conteúdo.
    pub fn hot(self) -> bool {
        matches!(self, Level::Lines | Level::Whole)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clash {
    pub other: i64,
    pub level: Level,
}

/// Arquivo por arquivo, quem mais mexe nele.
pub type Clashes = BTreeMap<String, Vec<Clash>>;

/// `(a, b)`: os commits de `a` já estão em `b`. Guarda o que `a` ainda não commitou.
pub type Joined = HashMap<(i64, i64), HashSet<String>>;

pub struct Side<'a> {
    pub task: i64,
    pub project: i64,
    pub dir: &'a Path,
    pub base: Option<&'a str>,
    pub files: &'a [FileChange],
    pub spans: Option<&'a Spans>,
    pub prints: Option<&'a Prints>,
}

/// Resolvido fora da interface; aliases de uma pasta compartilham a mesma chave.
pub fn directory_key(path: &Path) -> PathBuf {
    crate::sys::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Um escritor por tarefa, sem terminais arquivados ou encerrados. As pastas já vêm
/// canonicalizadas; várias abas de uma tarefa não aumentam o grupo.
pub fn shared_directories(writers: &[(i64, i64, PathBuf)]) -> Vec<Vec<i64>> {
    let mut groups: BTreeMap<(i64, &Path), Vec<i64>> = BTreeMap::new();
    for (task, project, dir) in writers {
        groups.entry((*project, dir)).or_default().push(*task);
    }
    groups
        .into_values()
        .filter_map(|mut tasks| {
            tasks.sort_unstable();
            tasks.dedup();
            (tasks.len() > 1).then_some(tasks)
        })
        .collect()
}

/// A pasta compartilhada tem seu próprio aviso, separado dos arquivos de cópias distintas.
fn rivals(a: &Side, b: &Side) -> bool {
    a.task != b.task && a.project == b.project && a.dir != b.dir
}

/// Os números de linha só se comparam quando as duas partiram do mesmo commit.
fn same_base(a: &Side, b: &Side) -> bool {
    a.base.is_some() && a.base == b.base
}

/// Criado, apagado ou binário: o arquivo inteiro está em jogo.
fn whole(f: &FileChange) -> bool {
    f.kind != ChangeKind::Modified || f.binary
}

pub fn find(sides: &[Side], joined: &Joined) -> HashMap<i64, Clashes> {
    let mut out: HashMap<i64, Clashes> = HashMap::new();
    for (i, a) in sides.iter().enumerate() {
        for b in &sides[i + 1..] {
            if !rivals(a, b) {
                continue;
            }
            let theirs: HashMap<&str, &FileChange> =
                b.files.iter().map(|f| (f.path.as_str(), f)).collect();
            for mine in a.files {
                let Some(other) = theirs.get(mine.path.as_str()) else { continue };
                let settled = [(a.task, b.task), (b.task, a.task)]
                    .iter()
                    .any(|pair| joined.get(pair).is_some_and(|open| !open.contains(&mine.path)));
                if settled {
                    continue;
                }
                let level = level_of(a, mine, b, other);
                for (from, to) in [(a.task, b.task), (b.task, a.task)] {
                    let list = out.entry(from).or_default().entry(mine.path.clone()).or_default();
                    list.push(Clash { other: to, level });
                    list.sort_by_key(|c| (c.level, c.other));
                }
            }
        }
    }
    out
}

fn level_of(a: &Side, fa: &FileChange, b: &Side, fb: &FileChange) -> Level {
    let print = |s: &Side| s.prints.and_then(|m| m.get(&fa.path)).cloned();
    if print(a).is_some_and(|mine| print(b) == Some(mine)) {
        return Level::Same;
    }
    if !same_base(a, b) {
        return Level::Unknown;
    }
    if whole(fa) || whole(fb) {
        return Level::Whole;
    }
    let get = |s: &Side| s.spans.and_then(|m| m.get(&fa.path)).cloned();
    match (get(a), get(b)) {
        (Some(x), Some(y)) if x.iter().any(|p| y.iter().any(|q| p.0 <= q.1 && q.0 <= p.1)) => {
            Level::Lines
        }
        (Some(_), Some(_)) => Level::Apart,
        _ => Level::Unknown,
    }
}

/// De quais arquivos vale ler o conteúdo: os que outra tarefa também alterou.
pub fn wanted(sides: &[Side]) -> HashMap<i64, Vec<String>> {
    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    for a in sides {
        for f in a.files {
            let shared =
                sides.iter().any(|b| rivals(a, b) && b.files.iter().any(|g| g.path == f.path));
            if shared {
                out.entry(a.task).or_default().push(f.path.clone());
            }
        }
    }
    out
}

/// Lê um `git diff -U0` e devolve, por arquivo, as linhas da base que ele toca.
pub fn parse_spans(diff: &str) -> Spans {
    let mut out = Spans::new();
    let (mut file, mut header) = (None::<String>, false);
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            (file, header) = (None, true);
        } else if header && line.starts_with("--- ") {
            // Caminhos com espaço ganham um tab no fim.
            file = line.strip_prefix("--- a/").map(|p| p.trim_end_matches('\t').to_string());
        } else if let Some(rest) = line.strip_prefix("@@ -") {
            header = false;
            let Some(file) = &file else { continue };
            let old = rest.split(' ').next().unwrap_or("");
            let (start, len) = old.split_once(',').unwrap_or((old, "1"));
            let (Ok(start), Ok(len)) = (start.parse::<u32>(), len.parse::<u32>()) else { continue };
            let span = if len == 0 {
                (2 * start + 1, 2 * start + 1)
            } else {
                (2 * start, 2 * (start + len - 1))
            };
            out.entry(file.clone()).or_default().push(span);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git;

    fn file(path: &str, kind: ChangeKind) -> FileChange {
        FileChange { path: path.into(), kind, added: 1, removed: 1, binary: false }
    }

    fn side<'a>(
        task: i64,
        dir: &'a str,
        base: Option<&'a str>,
        files: &'a [FileChange],
        spans: Option<&'a Spans>,
    ) -> Side<'a> {
        Side { task, project: 1, dir: Path::new(dir), base, files, spans, prints: None }
    }

    fn level(a: &Side, b: &Side) -> Option<Level> {
        let sides = [Side { ..*a }, Side { ..*b }];
        find(&sides, &Joined::new()).get(&a.task)?.values().next().map(|c| c[0].level)
    }

    #[test]
    fn one_warning_per_canonical_directory_and_project() {
        let home = tempfile::tempdir().unwrap();
        let real = home.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let alias = home.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let writers = [
            (1, 1, directory_key(&real)),
            (2, 1, directory_key(&alias)),
            (3, 1, directory_key(&real.join("..").join("real"))),
            (3, 1, directory_key(&real)), // Outra aba, mesma tarefa.
            (4, 2, directory_key(&real)), // Outro projeto, não participa.
        ];
        assert_eq!(shared_directories(&writers), [vec![1, 2, 3]]);
        assert!(shared_directories(&writers[..1]).is_empty());
        let f = [file("a.rs", ChangeKind::Modified)];
        let sides = [
            Side {
                task: 1,
                project: 1,
                dir: &writers[0].2,
                base: Some("c"),
                files: &f,
                spans: None,
                prints: None,
            },
            Side {
                task: 2,
                dir: &writers[1].2,
                project: 1,
                base: Some("c"),
                files: &f,
                spans: None,
                prints: None,
            },
        ];
        assert!(find(&sides, &Joined::new()).is_empty());
    }

    #[test]
    fn spans_from_a_diff() {
        let diff = "diff --git a/x y.rs b/x y.rs\nindex 1..2 100644\n--- a/x y.rs\t\n+++ b/x y.rs\t\n\
                    @@ -3 +3 @@\n--- a/enganoso\n@@ -10,4 +10,0 @@ fn a()\n@@ -20,0 +17,2 @@\n+novo\n";
        let spans = parse_spans(diff);
        assert_eq!(spans.len(), 1, "uma linha apagada que começa com -- não vira arquivo");
        assert_eq!(spans["x y.rs"], vec![(6, 6), (20, 26), (41, 41)]);
    }

    fn at(span: Span) -> Spans {
        Spans::from([("a.rs".to_string(), vec![span])])
    }

    #[test]
    fn levels() {
        let f = [file("a.rs", ChangeKind::Modified)];
        let (low, high, mid) = (at((2, 6)), at((8, 10)), at((6, 8)));
        let a = side(1, "/w/a", Some("c1"), &f, Some(&low));
        let far = side(2, "/w/b", Some("c1"), &f, Some(&high));
        assert_eq!(level(&a, &far), Some(Level::Apart), "linhas distintas ficam separadas");
        let near = side(2, "/w/b", Some("c1"), &f, Some(&mid));
        assert_eq!(level(&a, &near), Some(Level::Lines));
        let unread = side(2, "/w/b", Some("c1"), &f, None);
        assert_eq!(level(&a, &unread), Some(Level::Unknown));
        let same_folder = side(2, "/w/a", Some("c1"), &f, Some(&mid));
        assert_eq!(level(&a, &same_folder), None);
        let mut elsewhere = side(2, "/w/b", Some("c1"), &f, Some(&mid));
        elsewhere.project = 2;
        assert!(find(&[a, elsewhere], &Joined::new()).is_empty(), "outro projeto não alerta");
    }

    #[test]
    fn different_bases_never_claim_a_line_conflict() {
        let f = [file("a.rs", ChangeKind::Modified)];
        let gone = [file("a.rs", ChangeKind::Deleted)];
        let spans = at((2, 6));
        for (files, base) in [(&f, Some("c2")), (&gone, Some("c2")), (&f, None), (&gone, None)] {
            let a = side(1, "/w/a", Some("c1"), &f, Some(&spans));
            let b = side(2, "/w/b", base, files, Some(&spans));
            assert_eq!(level(&a, &b), Some(Level::Unknown));
        }
    }

    #[test]
    fn whole_files_have_no_lines_to_compare() {
        let f = [file("a.rs", ChangeKind::Modified)];
        let spans = at((2, 6));
        let a = side(1, "/w/a", Some("c1"), &f, Some(&spans));
        let mut image = f.clone();
        image[0].binary = true;
        for files in [
            image,
            [file("a.rs", ChangeKind::Deleted)],
            [file("a.rs", ChangeKind::Added)],
            [file("a.rs", ChangeKind::Untracked)],
        ] {
            let b = side(2, "/w/b", Some("c1"), &files, None);
            assert_eq!(level(&a, &b), Some(Level::Whole));
        }
    }

    #[test]
    fn a_rename_is_the_old_path_gone_and_a_new_one() {
        let renamed = [file("a.rs", ChangeKind::Deleted), file("b.rs", ChangeKind::Untracked)];
        let edited = [file("a.rs", ChangeKind::Modified)];
        let sides =
            [side(1, "/w/a", Some("c"), &renamed, None), side(2, "/w/b", Some("c"), &edited, None)];
        let found = find(&sides, &Joined::new());
        assert_eq!(found[&2].keys().collect::<Vec<_>>(), ["a.rs"]);
        assert_eq!(found[&2]["a.rs"], [Clash { other: 1, level: Level::Whole }]);
    }

    #[test]
    fn joined_work_only_clashes_in_what_is_still_open() {
        let f = [file("a.rs", ChangeKind::Modified), file("b.rs", ChangeKind::Modified)];
        let sides = [side(1, "/a", Some("c"), &f, None), side(2, "/b", Some("c"), &f, None)];
        for pair in [(1, 2), (2, 1)] {
            assert!(find(&sides, &Joined::from([(pair, HashSet::new())])).is_empty());
            let open = Joined::from([(pair, HashSet::from(["b.rs".to_string()]))]);
            let found = find(&sides, &open);
            assert_eq!(found[&1].keys().collect::<Vec<_>>(), ["b.rs"]);
        }
    }

    #[test]
    fn only_shared_files_are_worth_reading() {
        let a = [file("a.rs", ChangeKind::Modified), file("b.rs", ChangeKind::Modified)];
        let b = [file("b.rs", ChangeKind::Modified)];
        let sides = [side(1, "/a", Some("c"), &a, None), side(2, "/b", Some("c"), &b, None)];
        assert_eq!(
            wanted(&sides),
            HashMap::from([(1, vec!["b.rs".into()]), (2, vec!["b.rs".into()])])
        );
        let sides = [side(1, "/a", None, &a, None), side(2, "/b", Some("d"), &b, None)];
        assert_eq!(wanted(&sides).len(), 2, "o conteúdo se compara mesmo entre bases distintas");
        let c = [file("c.rs", ChangeKind::Modified)];
        let sides = [side(1, "/a", None, &a, None), side(2, "/b", Some("c"), &c, None)];
        assert!(wanted(&sides).is_empty());
    }

    #[test]
    fn identical_content_is_not_a_conflict() {
        let new = [file("a.rs", ChangeKind::Untracked)];
        let print = |p: &str| Prints::from([("a.rs".to_string(), p.into())]);
        let (one, two) = (print("um"), print("dois"));
        for base in [Some("c"), Some("d"), None] {
            let mine = Side { prints: Some(&one), ..side(1, "/a", Some("c"), &new, None) };
            let mut theirs = Side { prints: Some(&one), ..side(2, "/b", base, &new, None) };
            assert_eq!(level(&mine, &theirs), Some(Level::Same));
            theirs.prints = Some(&two);
            let differ = if base == Some("c") { Level::Whole } else { Level::Unknown };
            assert_eq!(level(&mine, &theirs), Some(differ));
        }
    }

    fn run(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git").arg("-C").arg(dir).args(args).status();
        assert!(ok.unwrap().success(), "git {args:?}");
    }

    #[test]
    fn real_copies() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        run(repo, &["init", "-q", "-b", "main"]);
        for (key, value) in [("user.email", "t@example.com"), ("user.name", "t")] {
            run(repo, &["config", key, value]);
        }
        run(repo, &["config", "commit.gpgsign", "false"]);
        let body: String = (1..=20).map(|n| format!("{n}\n")).collect();
        for name in ["linhas", "velho", "some"] {
            std::fs::write(repo.join(name), &body).unwrap();
        }
        run(repo, &["add", "-A"]);
        run(repo, &["commit", "-qm", "c"]);
        let base = git::head_commit(repo).unwrap();
        let trees =
            ["a", "b"].map(|n| git::create_worktree_at(repo, n, base.clone()).unwrap().path);
        for (i, tree) in trees.iter().enumerate() {
            let write = |name: &str, body: &[u8]| std::fs::write(tree.join(name), body).unwrap();
            let line = if i == 0 { "\n2\n" } else { "\n19\n" };
            write("linhas", body.replace(line, "\nmudou\n").as_bytes());
            write("novo igual", b"x\n");
            write("novo diferente", format!("{i}\n").as_bytes());
            write("imagem igual", b"\0x");
            write("imagem diferente", &[0, i as u8]);
            std::fs::remove_file(tree.join("some")).unwrap();
        }
        std::fs::rename(trees[0].join("velho"), trees[0].join("renomeado")).unwrap();
        std::fs::write(trees[1].join("velho"), "outro\n").unwrap();

        let files = trees.each_ref().map(|t| git::changes(t, &base).unwrap());
        let sides = |read: &[(Spans, Prints); 2]| {
            let found = find(
                &[0, 1].map(|i| Side {
                    task: i as i64,
                    project: 1,
                    dir: &trees[i],
                    base: Some(&base),
                    files: &files[i],
                    spans: Some(&read[i].0),
                    prints: Some(&read[i].1),
                }),
                &Joined::new(),
            );
            found[&0].iter().map(|(p, c)| (p.clone(), c[0].level)).collect::<Vec<_>>()
        };
        let paths = wanted(&[0, 1].map(|i| Side {
            task: i as i64,
            project: 1,
            dir: &trees[i],
            base: Some(&base),
            files: &files[i],
            spans: None,
            prints: None,
        }));
        let read = [0, 1].map(|i| {
            let paths = &paths[&(i as i64)];
            let mut spans = parse_spans(&git::bare_diff(&trees[i], &base, paths).unwrap());
            for path in paths {
                spans.entry(path.clone()).or_default();
            }
            (spans, git::fingerprints(&trees[i], paths))
        });
        let expected = [
            ("imagem diferente", Level::Whole),
            ("imagem igual", Level::Same),
            ("linhas", Level::Apart),
            ("novo diferente", Level::Whole),
            ("novo igual", Level::Same),
            ("some", Level::Same),
            ("velho", Level::Whole),
        ];
        assert_eq!(sides(&read), expected.map(|(p, l)| (p.to_string(), l)));
    }
}
