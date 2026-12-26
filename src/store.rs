//! Projetos e tarefas em SQLite.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{params, Connection, Row};

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: i64,
    pub project_id: i64,
    pub title: String,
    pub harness: String,
    /// Onde o agente trabalha: o worktree, ou a própria pasta do projeto.
    pub dir: PathBuf,
    /// Só existe quando a tarefa tem worktree próprio.
    pub branch: Option<String>,
    pub base_commit: Option<String>,
}

pub struct Store {
    db: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path)?)
    }

    fn init(db: Connection) -> Result<Self> {
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS project (
                id INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                path TEXT NOT NULL UNIQUE
             );
             CREATE TABLE IF NOT EXISTS task (
                id INTEGER PRIMARY KEY,
                project_id INTEGER NOT NULL REFERENCES project(id) ON DELETE CASCADE,
                title TEXT NOT NULL,
                harness TEXT NOT NULL,
                dir TEXT NOT NULL,
                branch TEXT,
                base_commit TEXT
             );",
        )?;
        Ok(Self { db })
    }

    pub fn projects(&self) -> Result<Vec<Project>> {
        let mut q = self.db.prepare("SELECT id, name, path FROM project ORDER BY id")?;
        let rows = q.query_map([], |r| {
            Ok(Project { id: r.get(0)?, name: r.get(1)?, path: path(r, 2)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn add_project(&self, name: &str, path: &Path) -> Result<Project> {
        self.db.execute(
            "INSERT INTO project (name, path) VALUES (?1, ?2)",
            params![name, path.to_string_lossy()],
        )?;
        Ok(Project { id: self.db.last_insert_rowid(), name: name.into(), path: path.into() })
    }

    pub fn remove_project(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM project WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn tasks(&self) -> Result<Vec<Task>> {
        let mut q = self.db.prepare(
            "SELECT id, project_id, title, harness, dir, branch, base_commit FROM task ORDER BY id",
        )?;
        let rows = q.query_map([], |r| {
            Ok(Task {
                id: r.get(0)?,
                project_id: r.get(1)?,
                title: r.get(2)?,
                harness: r.get(3)?,
                dir: path(r, 4)?,
                branch: r.get(5)?,
                base_commit: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Grava a tarefa e preenche o `id`.
    pub fn add_task(&self, task: &mut Task) -> Result<()> {
        self.db.execute(
            "INSERT INTO task (project_id, title, harness, dir, branch, base_commit)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                task.project_id,
                task.title,
                task.harness,
                task.dir.to_string_lossy(),
                task.branch,
                task.base_commit
            ],
        )?;
        task.id = self.db.last_insert_rowid();
        Ok(())
    }

    pub fn remove_task(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM task WHERE id = ?1", [id])?;
        Ok(())
    }
}

fn path(row: &Row, index: usize) -> rusqlite::Result<PathBuf> {
    row.get::<_, String>(index).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub/dados.db");
        let store = Store::open(&file).unwrap();
        let p = store.add_project("loja", Path::new("/tmp/loja")).unwrap();
        assert!(store.add_project("loja", Path::new("/tmp/loja")).is_err());
        let mut t = Task {
            id: 0,
            project_id: p.id,
            title: "Ação".into(),
            harness: "codex".into(),
            dir: "/tmp/w".into(),
            branch: Some("enxame/acao".into()),
            base_commit: None,
        };
        store.add_task(&mut t).unwrap();
        drop(store);
        let store = Store::open(&file).unwrap();
        assert_eq!(store.tasks().unwrap(), vec![t]);
        store.remove_project(p.id).unwrap();
        assert!(store.tasks().unwrap().is_empty());
    }
}
