//! Comandos nomeados de um projeto: o que fica no banco e o que dá para sugerir a
//! partir dos arquivos dele. Nada aqui executa coisa alguma.

use std::path::Path;

use anyhow::Result;
use rusqlite::params;

use crate::store::Store;

pub mod proof;

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub id: i64,
    pub name: String,
    pub line: String,
    /// A pessoa disse que ele verifica o código: só então o resultado vale como prova.
    pub verify: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub name: String,
    pub line: String,
    /// O que o arquivo do projeto diz que o comando faz, para a pessoa conferir.
    pub detail: String,
}

impl Suggestion {
    /// O nome diz que é um teste que termina. Só adianta a marca no formulário.
    pub fn looks_like_test(&self) -> bool {
        let words: Vec<String> = self
            .name
            .split(|c: char| !c.is_alphanumeric())
            .map(|w| w.to_ascii_lowercase())
            .collect();
        let has = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
        has(&["test", "tests", "testar", "teste", "testes", "pytest"])
            && !has(&["watch", "ui", "dev"])
    }
}

fn read_command(r: &rusqlite::Row) -> rusqlite::Result<Command> {
    Ok(Command { id: r.get(0)?, name: r.get(1)?, line: r.get(2)?, verify: r.get(3)? })
}

impl Store {
    pub fn commands(&self, project: i64) -> Result<Vec<Command>> {
        let mut q = self.db.prepare(
            "SELECT id, name, line, verify FROM command WHERE project_id = ?1 ORDER BY id",
        )?;
        let rows = q.query_map([project], read_command)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn command(&self, id: i64) -> Result<Option<Command>> {
        let mut q = self.db.prepare("SELECT id, name, line, verify FROM command WHERE id = ?1")?;
        let mut rows = q.query_map([id], read_command)?;
        Ok(rows.next().transpose()?)
    }

    /// Sem `id`, cria. Devolve o `id` gravado.
    pub fn save_command(
        &self,
        project: i64,
        id: Option<i64>,
        name: &str,
        line: &str,
        verify: bool,
    ) -> Result<i64> {
        match id {
            Some(id) => {
                self.db.execute(
                    "UPDATE command SET name = ?2, line = ?3, verify = ?4 WHERE id = ?1",
                    params![id, name, line, verify],
                )?;
                // Sem a marca ele roda sem registrar nada, e a prova antiga enganaria se a
                // marca voltasse.
                if !verify {
                    self.db.execute("DELETE FROM proof WHERE command_id = ?1", [id])?;
                }
                Ok(id)
            }
            None => {
                self.db.execute(
                    "INSERT INTO command (project_id, name, line, verify) VALUES (?1, ?2, ?3, ?4)",
                    params![project, name, line, verify],
                )?;
                Ok(self.db.last_insert_rowid())
            }
        }
    }

    pub fn remove_command(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM command WHERE id = ?1", [id])?;
        Ok(())
    }
}

/// Os arquivos do repositório são de terceiros: um nome que o shell interpretaria não
/// vira sugestão.
fn safe(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 60
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.:-/@".contains(c))
}

const MAX_FILE: u64 = 512 * 1024;
const MAX_EACH: usize = 12;

fn read(dir: &Path, name: &str) -> Option<String> {
    let path = dir.join(name);
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// Uma linha curta e sem caracteres que bagunçariam a tela.
fn shown(text: &str) -> String {
    let mut line: String =
        text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect();
    if text.chars().nth(200).is_some() {
        line.push('…');
    }
    line
}

fn suggestion(name: impl Into<String>, line: impl Into<String>, detail: &str) -> Suggestion {
    Suggestion { name: name.into(), line: line.into(), detail: shown(detail) }
}

/// Lê os arquivos do projeto; bloqueia, então chame fora da thread da tela.
pub fn suggest(dir: &Path) -> Vec<Suggestion> {
    let mut out = vec![];
    if let Some(body) = read(dir, "package.json") {
        out.extend(node(dir, &body));
    }
    if dir.join("Cargo.toml").is_file() {
        for (name, line) in
            [("Rodar", "cargo run"), ("Testar", "cargo test"), ("Build", "cargo build")]
        {
            out.push(suggestion(name, line, "Cargo.toml"));
        }
    }
    if let Some(body) = read(dir, "Makefile").or_else(|| read(dir, "makefile")) {
        out.extend(
            make_targets(&body)
                .into_iter()
                .map(|t| suggestion(t.clone(), format!("make {t}"), "Makefile")),
        );
    }
    if let Some(body) = read(dir, "pyproject.toml") {
        out.extend(python(dir, &body));
    }
    out
}

fn manager(dir: &Path, package: &serde_json::Value) -> &'static str {
    let locks = [
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
        ("package-lock.json", "npm"),
    ];
    if let Some((_, m)) = locks.iter().find(|(f, _)| dir.join(f).is_file()) {
        return m;
    }
    let declared = package["packageManager"].as_str().unwrap_or("");
    ["pnpm", "yarn", "bun"].into_iter().find(|m| declared.starts_with(m)).unwrap_or("npm")
}

fn node(dir: &Path, body: &str) -> Vec<Suggestion> {
    let Ok(package) = serde_json::from_str::<serde_json::Value>(body) else { return vec![] };
    let Some(scripts) = package["scripts"].as_object() else { return vec![] };
    let with = manager(dir, &package);
    let mut names: Vec<&String> = scripts
        .keys()
        .filter(|n| safe(n))
        // `pre…` e `post…` rodam junto com o principal.
        .filter(|n| {
            !["pre", "post"]
                .iter()
                .any(|p| n.strip_prefix(p).is_some_and(|rest| scripts.contains_key(rest)))
        })
        .collect();
    let rank = |n: &str| {
        ["dev", "start", "test", "build", "lint"].iter().position(|k| *k == n).unwrap_or(9)
    };
    names.sort_by_key(|n| rank(n));
    names
        .into_iter()
        .take(MAX_EACH)
        .map(|n| {
            let detail: Vec<&str> = [format!("pre{n}"), n.clone(), format!("post{n}")]
                .iter()
                .filter_map(|k| scripts.get(k).and_then(|v| v.as_str()))
                .collect();
            suggestion(n.clone(), format!("{with} run {n}"), &detail.join(" · "))
        })
        .collect()
}

fn make_targets(body: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for line in body.lines() {
        if line.starts_with(['\t', ' ', '#', '.']) {
            continue;
        }
        let Some((target, rest)) = line.split_once(':') else { continue };
        // `X := y` é variável, e `%` é regra genérica.
        if rest.starts_with('=') || rest.starts_with(":=") || target.contains(['=', '%', '$']) {
            continue;
        }
        for t in target.split_whitespace().filter(|t| safe(t)) {
            if !out.iter().any(|o| o == t) && out.len() < MAX_EACH {
                out.push(t.to_string());
            }
        }
    }
    out
}

fn python(dir: &Path, body: &str) -> Vec<Suggestion> {
    let prefix = [("uv.lock", "uv run "), ("poetry.lock", "poetry run "), ("pdm.lock", "pdm run ")]
        .iter()
        .find(|(f, _)| dir.join(f).is_file())
        .map_or("", |(_, p)| *p);
    let mut out = vec![];
    let (mut section, mut tests) = (String::new(), false);
    for line in body.lines().map(str::trim) {
        if let Some(head) = line.strip_prefix('[') {
            section = head.split(']').next().unwrap_or("").trim_start_matches('[').to_string();
            tests |= section.starts_with("tool.pytest");
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let name = key.trim().trim_matches('"');
        if !safe(name) || out.len() >= MAX_EACH {
            continue;
        }
        let value = value.trim().trim_matches('"');
        match section.as_str() {
            "project.scripts" | "tool.poetry.scripts" => {
                out.push(suggestion(name, format!("{prefix}{name}"), value))
            }
            "tool.poe.tasks" => out.push(suggestion(name, format!("{prefix}poe {name}"), value)),
            _ => {}
        }
    }
    if tests {
        out.push(suggestion("Testar", format!("{prefix}pytest"), "pyproject.toml"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(dir: &Path) -> Vec<String> {
        suggest(dir).into_iter().map(|s| s.line).collect()
    }

    #[test]
    fn package_scripts_use_the_manager_of_the_lockfile() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"{"scripts":{"zeta":"z","test":"jest","pretest":"tsc","dev":"vite",
            "x; rm -rf ~":"mau","--help":"mau","$(id)":"mau"}}"#;
        std::fs::write(dir.path().join("package.json"), body).unwrap();
        assert_eq!(lines(dir.path()), ["npm run dev", "npm run test", "npm run zeta"]);
        assert_eq!(suggest(dir.path())[1].detail, "tsc · jest");
        std::fs::write(dir.path().join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(lines(dir.path())[0], "pnpm run dev");
    }

    #[test]
    fn only_tests_that_end_come_marked() {
        let marked = |name: &str| suggestion(name, "x", "").looks_like_test();
        assert!(marked("Testar") && marked("test:unit") && marked("tests"));
        assert!(!marked("Rodar") && !marked("test:watch") && !marked("latest"));
    }

    #[test]
    fn cargo_make_and_python() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::write(p.join("Cargo.toml"), "[package]").unwrap();
        std::fs::write(
            p.join("Makefile"),
            "CC := gcc\nX = a:b\n.PHONY: all\nall build: dep\n\techo: nao\n%.o: %.c\n",
        )
        .unwrap();
        std::fs::write(
            p.join("pyproject.toml"),
            "[project]\nname = \"x\"\n[project.scripts]\nservir = \"x:main\"\n[tool.pytest.ini_options]\n",
        )
        .unwrap();
        std::fs::write(p.join("uv.lock"), "").unwrap();
        assert_eq!(
            lines(p),
            [
                "cargo run",
                "cargo test",
                "cargo build",
                "make all",
                "make build",
                "uv run servir",
                "uv run pytest"
            ]
        );
    }

    #[test]
    fn commands_are_saved_per_project_and_go_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("d.db")).unwrap();
        let a = store.add_project("a", Path::new("/a")).unwrap();
        let b = store.add_project("b", Path::new("/b")).unwrap();
        let id = store.save_command(a.id, None, "Rodar", "npm run dev", false).unwrap();
        store.save_command(b.id, None, "Outro", "make", false).unwrap();
        store.save_command(a.id, Some(id), "Subir", "pnpm dev", true).unwrap();
        let got = Command { id, name: "Subir".into(), line: "pnpm dev".into(), verify: true };
        assert_eq!(store.commands(a.id).unwrap(), vec![got.clone()]);
        assert_eq!(store.command(id).unwrap(), Some(got));
        store.remove_project(a.id).unwrap();
        assert_eq!(store.command(id).unwrap(), None);
        let other = store.commands(b.id).unwrap()[0].id;
        store.remove_command(other).unwrap();
        assert!(store.commands(b.id).unwrap().is_empty());
    }
}
