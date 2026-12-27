//! Quem mais mexe nos mesmos arquivos. Lógica pura: recebe o que cada tarefa mudou.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

use crate::git::{ChangeKind, FileChange};

/// Trecho da base em coordenadas dobradas: a linha `n` vale `2n` e o vão depois dela,
/// `2n + 1`. Assim uma inserção também ocupa um lugar.
pub type Span = (u32, u32);

pub type Spans = HashMap<String, Vec<Span>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Trechos que se sobrepõem. Vem antes para ser citado primeiro.
    Lines,
    File,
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
}

/// Mesma pasta é o mesmo arquivo de verdade, não um conflito.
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
                let level = if same_base(a, b) && overlapping(a, mine, b, other) {
                    Level::Lines
                } else {
                    Level::File
                };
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

fn overlapping(a: &Side, fa: &FileChange, b: &Side, fb: &FileChange) -> bool {
    if whole(fa) || whole(fb) {
        return true;
    }
    let get = |s: &Side| s.spans.and_then(|m| m.get(&fa.path)).cloned();
    match (get(a), get(b)) {
        (Some(x), Some(y)) => x.iter().any(|p| y.iter().any(|q| p.0 <= q.1 && q.0 <= p.1)),
        _ => false,
    }
}

/// De quais arquivos vale ler os trechos: os alterados que outra tarefa, partindo do
/// mesmo commit, também alterou.
pub fn wanted(sides: &[Side]) -> HashMap<i64, Vec<String>> {
    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    for a in sides {
        for f in a.files.iter().filter(|f| !whole(f)) {
            let shared = sides.iter().any(|b| {
                rivals(a, b)
                    && same_base(a, b)
                    && b.files.iter().any(|g| g.path == f.path && !whole(g))
            });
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
        Side { task, project: 1, dir: Path::new(dir), base, files, spans }
    }

    fn level(a: &Side, b: &Side) -> Option<Level> {
        let sides = [
            side(a.task, a.dir.to_str().unwrap(), a.base, a.files, a.spans),
            side(b.task, b.dir.to_str().unwrap(), b.base, b.files, b.spans),
        ];
        find(&sides, &Joined::new()).get(&a.task)?.values().next().map(|c| c[0].level)
    }

    #[test]
    fn spans_from_a_diff() {
        let diff = "diff --git a/x y.rs b/x y.rs\nindex 1..2 100644\n--- a/x y.rs\t\n+++ b/x y.rs\t\n\
                    @@ -3 +3 @@\n--- a/enganoso\n@@ -10,4 +10,0 @@ fn a()\n@@ -20,0 +17,2 @@\n+novo\n";
        let spans = parse_spans(diff);
        assert_eq!(spans.len(), 1, "uma linha apagada que começa com -- não vira arquivo");
        assert_eq!(spans["x y.rs"], vec![(6, 6), (20, 26), (41, 41)]);
    }

    #[test]
    fn levels() {
        let f = [file("a.rs", ChangeKind::Modified)];
        let spans = |s: Span| Spans::from([("a.rs".to_string(), vec![s])]);
        let (low, high, mid) = (spans((2, 6)), spans((8, 10)), spans((6, 8)));
        let a = side(1, "/w/a", Some("c1"), &f, Some(&low));
        let far = side(2, "/w/b", Some("c1"), &f, Some(&high));
        assert_eq!(level(&a, &far), Some(Level::File));
        let near = side(2, "/w/b", Some("c1"), &f, Some(&mid));
        assert_eq!(level(&a, &near), Some(Level::Lines));
        let other_base = side(2, "/w/b", Some("c2"), &f, Some(&mid));
        assert_eq!(level(&a, &other_base), Some(Level::File));
        let unread = side(2, "/w/b", Some("c1"), &f, None);
        assert_eq!(level(&a, &unread), Some(Level::File));
        let same_folder = side(2, "/w/a", Some("c1"), &f, Some(&mid));
        assert_eq!(level(&a, &same_folder), None);
        let gone = [file("a.rs", ChangeKind::Deleted)];
        let deleted = side(2, "/w/b", Some("c1"), &gone, None);
        assert_eq!(level(&a, &deleted), Some(Level::Lines));
        let mut elsewhere = side(2, "/w/b", Some("c1"), &f, Some(&mid));
        elsewhere.project = 2;
        assert!(find(&[a, elsewhere], &Joined::new()).is_empty());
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
        let sides = [side(1, "/a", None, &a, None), side(2, "/b", Some("c"), &b, None)];
        assert!(wanted(&sides).is_empty());
    }
}
