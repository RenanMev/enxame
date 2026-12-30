//! Projetos e tarefas em SQLite.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{params, Connection, Row};

use crate::flow::{
    engine::Run,
    model::{agent_flows, examples, Flow},
};

mod extras;
mod kanban;
mod opened;
pub use extras::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub path: PathBuf,
    /// Comando que prepara cada cópia criada por um fluxo, como copiar o `.env`.
    pub setup: String,
}

/// Um fluxo desenhado pela pessoa.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedFlow {
    pub id: i64,
    pub flow: Flow,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: i64,
    pub project_id: i64,
    pub title: String,
    pub harness: String,
    /// `None`: o padrão do agente.
    pub model: Option<String>,
    /// Onde o agente trabalha: o worktree, ou a própria pasta do projeto.
    pub dir: PathBuf,
    /// Só existe quando a tarefa tem worktree próprio.
    pub branch: Option<String>,
    pub base_commit: Option<String>,
}

mod queue;

pub struct Store {
    pub(crate) db: Connection,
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
                base_commit TEXT,
                model TEXT
             );",
        )?;
        // Bancos criados antes de existir a escolha de modelo.
        let has_model = db
            .prepare("SELECT 1 FROM pragma_table_info('task') WHERE name = 'model'")?
            .exists([])?;
        if !has_model {
            db.execute_batch("ALTER TABLE task ADD COLUMN model TEXT;")?;
        }
        let has_setup = db
            .prepare("SELECT 1 FROM pragma_table_info('project') WHERE name = 'setup'")?
            .exists([])?;
        if !has_setup {
            db.execute_batch("ALTER TABLE project ADD COLUMN setup TEXT NOT NULL DEFAULT '';")?;
        }
        let has_archived = db
            .prepare("SELECT 1 FROM pragma_table_info('task') WHERE name = 'archived'")?
            .exists([])?;
        if !has_archived {
            db.execute_batch("ALTER TABLE task ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;")?;
        }
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS command (
                id INTEGER PRIMARY KEY,
                project_id INTEGER NOT NULL REFERENCES project(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                line TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS setup_approval (
                project_id INTEGER PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE,
                digest TEXT NOT NULL
             );",
        )?;
        crate::commands::proof::prepare(&db)?;
        extras::init(&db)?;
        queue::prepare(&db)?;
        opened::prepare(&db)?;
        kanban::prepare(&db)?;
        let store = Self { db };
        // Tudo ou nada: pela metade, a próxima abertura pularia o que faltou.
        let tx = store.db.unchecked_transaction()?;
        let had_flows = tx
            .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'flow'")?
            .exists([])?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS flow (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS flow_run (
                task_id INTEGER PRIMARY KEY REFERENCES task(id) ON DELETE CASCADE,
                body TEXT NOT NULL
             );",
        )?;
        // Só na primeira vez: um exemplo apagado não volta.
        if !had_flows {
            for flow in examples() {
                store.add_flow(&flow)?;
            }
        }
        if kanban::link_flows(&tx)? {
            for flow in agent_flows() {
                store.add_flow(&flow)?;
            }
        }
        tx.commit()?;
        Ok(store)
    }

    // ---- fluxos ----

    pub fn flows(&self) -> Result<Vec<SavedFlow>> {
        let mut q = self.db.prepare("SELECT id, body FROM flow ORDER BY id")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?;
        let mut out = vec![];
        for row in rows {
            let (id, body) = row?;
            out.extend(readable("fluxo", id, &body).map(|flow| SavedFlow { id, flow }));
        }
        Ok(out)
    }

    pub fn add_flow(&self, flow: &Flow) -> Result<i64> {
        self.db.execute("INSERT INTO flow (body) VALUES (?1)", [serde_json::to_string(flow)?])?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn save_flow(&self, id: i64, flow: &Flow) -> Result<()> {
        self.db.execute(
            "UPDATE flow SET body = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(flow)?],
        )?;
        Ok(())
    }

    pub fn remove_flow(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM flow WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn runs(&self) -> Result<Vec<(i64, Run)>> {
        let mut out = vec![];
        for (id, body) in self.run_bodies()? {
            let Ok(run) = Run::from_saved(&body) else { continue };
            // Uma versão anterior gravava a saída dos testes; a leitura já a tirou.
            if serde_json::from_str::<Run>(&body)? != run {
                self.save_run(id, &run)?;
            }
            out.push((id, run));
        }
        Ok(out)
    }

    /// As tarefas cujo andamento não dá para ler, e por quê. Ele continua intacto no banco.
    pub fn unreadable_runs(&self) -> Result<Vec<(i64, String)>> {
        let bodies = self.run_bodies()?.into_iter();
        Ok(bodies
            .filter_map(|(id, b)| Some((id, Run::from_saved(&b).err()?.to_string())))
            .collect())
    }

    fn run_bodies(&self) -> Result<Vec<(i64, String)>> {
        let mut q = self.db.prepare("SELECT task_id, body FROM flow_run")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn save_run(&self, task: i64, run: &Run) -> Result<()> {
        self.db.execute(
            "INSERT INTO flow_run (task_id, body) VALUES (?1, ?2)
             ON CONFLICT(task_id) DO UPDATE SET body = excluded.body",
            params![task, run.to_saved()?],
        )?;
        Ok(())
    }

    // ---- projetos ----

    pub fn set_setup(&self, project: i64, setup: &str) -> Result<()> {
        self.db.execute("UPDATE project SET setup = ?2 WHERE id = ?1", params![project, setup])?;
        Ok(())
    }

    /// Uma aprovação por projeto: aprovar outra receita substitui a anterior.
    pub fn approve_setup(&self, project: i64, digest: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO setup_approval (project_id, digest) VALUES (?1, ?2)
             ON CONFLICT(project_id) DO UPDATE SET digest = excluded.digest",
            params![project, digest],
        )?;
        Ok(())
    }

    pub fn setup_approval(&self, project: i64) -> Result<Option<String>> {
        let mut q = self.db.prepare("SELECT digest FROM setup_approval WHERE project_id = ?1")?;
        let mut rows = q.query_map([project], |r| r.get(0))?;
        Ok(rows.next().transpose()?)
    }

    pub fn projects(&self) -> Result<Vec<Project>> {
        let mut q = self.db.prepare("SELECT id, name, path, setup FROM project ORDER BY id")?;
        let rows = q.query_map([], |r| {
            Ok(Project { id: r.get(0)?, name: r.get(1)?, path: path(r, 2)?, setup: r.get(3)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn add_project(&self, name: &str, path: &Path) -> Result<Project> {
        self.db.execute(
            "INSERT INTO project (name, path) VALUES (?1, ?2)",
            params![name, path.to_string_lossy()],
        )?;
        let id = self.db.last_insert_rowid();
        Ok(Project { id, name: name.into(), path: path.into(), setup: String::new() })
    }

    pub fn remove_project(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM project WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn tasks(&self) -> Result<Vec<Task>> {
        let mut q = self.db.prepare(
            "SELECT id, project_id, title, harness, dir, branch, base_commit, model FROM task ORDER BY id",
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
                model: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Grava a tarefa e preenche o `id`.
    pub fn add_task(&self, task: &mut Task) -> Result<()> {
        self.db.execute(
            "INSERT INTO task (project_id, title, harness, dir, branch, base_commit, model)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                task.project_id,
                task.title,
                task.harness,
                task.dir.to_string_lossy(),
                task.branch,
                task.base_commit,
                task.model
            ],
        )?;
        task.id = self.db.last_insert_rowid();
        Ok(())
    }

    pub fn rename_task(&self, id: i64, title: &str) -> Result<()> {
        self.db.execute("UPDATE task SET title = ?2 WHERE id = ?1", params![id, title])?;
        Ok(())
    }

    pub fn remove_task(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM task WHERE id = ?1", [id])?;
        Ok(())
    }
}

/// Uma linha que não dá para ler fica no banco, mas não impede o app de abrir.
fn readable<T: serde::de::DeserializeOwned>(what: &str, id: i64, body: &str) -> Option<T> {
    serde_json::from_str(body).map_err(|e| eprintln!("enxame: não li o {what} {id}: {e}")).ok()
}

fn path(row: &Row, index: usize) -> rusqlite::Result<PathBuf> {
    row.get::<_, String>(index).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::flow::{
        engine::{Event, Place},
        notice::{Notice, Outcome},
    };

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
            model: Some("gpt-x".into()),
            dir: "/tmp/w".into(),
            branch: Some("enxame/acao".into()),
            base_commit: None,
        };
        store.add_task(&mut t).unwrap();
        store.set_setup(p.id, "npm install").unwrap();
        store.approve_setup(p.id, "antiga").unwrap();
        store.approve_setup(p.id, "nova").unwrap();
        let mut flow = store.flows().unwrap().remove(0);
        flow.flow.name = "Meu".into();
        store.save_flow(flow.id, &flow.flow).unwrap();
        store.remove_flow(2).unwrap();
        let root = Place { dir: "/tmp/w".into(), branch: "b".into(), base: "c".into() };
        let mut run = Run::new(flow.flow.clone(), "pedido".into(), root);
        run.start();
        store.save_run(t.id, &run).unwrap();
        drop(store);
        let store = Store::open(&file).unwrap();
        assert_eq!(store.tasks().unwrap(), vec![t.clone()]);
        assert_eq!(store.projects().unwrap()[0].setup, "npm install");
        assert_eq!(store.setup_approval(p.id).unwrap().as_deref(), Some("nova"));
        let flows = store.flows().unwrap();
        assert_eq!(
            flows.len(),
            examples().len() + agent_flows().len() - 1,
            "o exemplo apagado não volta"
        );
        assert_eq!(flows[0], flow);
        assert_eq!(store.runs().unwrap(), vec![(t.id, run)]);
        store.remove_project(p.id).unwrap();
        assert_eq!(store.setup_approval(p.id).unwrap(), None);
        assert!(store.runs().unwrap().is_empty());
        assert!(store.tasks().unwrap().is_empty());
    }

    fn bodies(store: &Store) -> String {
        store.run_bodies().unwrap().into_iter().map(|(_, body)| body).collect()
    }

    #[test]
    fn output_saved_by_an_older_version_leaves_the_disk_when_read() {
        let dir = tempfile::tempdir().unwrap();
        let (store, task) = with_task(&dir.path().join("dados.db"));
        let mut run = ralph_run();
        run.start();
        fail(&mut run, "SEGREDO");
        store.save_run(task, &run).unwrap();
        assert!(!bodies(&store).contains("SEGREDO"));

        let old = serde_json::to_string(&run).unwrap();
        assert!(old.contains("SEGREDO"));
        store.db.execute("UPDATE flow_run SET body = ?1", [old]).unwrap();
        let read = store.runs().unwrap().remove(0).1;
        assert_eq!(read.attempt(), Some((2, 3)));
        assert!(!bodies(&store).contains("SEGREDO"));
    }

    #[test]
    fn opening_twice_keeps_the_attempts_and_the_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dados.db");
        let (store, task) = with_task(&file);
        let mut run = ralph_run();
        run.start();
        fail(&mut run, "um");
        fail(&mut run, "dois");
        run.on(Event::Clock { ran: Duration::from_secs(90) });
        let left = run.remaining();
        assert!(left.is_some());
        store.save_run(task, &run).unwrap();
        drop(store);
        for _ in 0..2 {
            let store = Store::open(&file).unwrap();
            let (id, mut run) = store.runs().unwrap().remove(0);
            run.pause();
            assert_eq!((id, run.attempt(), run.remaining()), (task, Some((3, 3)), left));
            store.save_run(task, &run).unwrap();
        }
    }

    /// O app cai depois de abrir o terminal e antes de gravar que ele abriu.
    #[test]
    fn a_crash_between_sending_and_confirming_shows_in_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dados.db");
        let (store, task) = with_task(&file);
        let mut run = ralph_run();
        run.start();
        store.save_run(task, &run).unwrap();
        drop(store);
        let sent = |store: &Store| {
            let run = store.runs().unwrap().remove(0).1;
            let dispatch = run.steps[&2].dispatch.clone().unwrap();
            (dispatch.round, dispatch.sent)
        };
        let store = Store::open(&file).unwrap();
        assert_eq!(sent(&store), (1, false));
        run.on(Event::Sent { step: 2, round: 1, process: None });
        store.save_run(task, &run).unwrap();
        drop(store);
        assert_eq!(sent(&Store::open(&file).unwrap()), (1, true));
    }

    #[test]
    fn an_older_database_keeps_its_flows_and_runs() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dados.db");
        let step = |state: &str, round: u32| {
            format!(
                r#"{{"state":"{state}","round":{round},"returns":0,"reminded":false,
                "nagged":false,"received":"","summary":"","note":"","undelivered":false,
                "arrived":{{}},"merged":0,"resolving":false}}"#
            )
        };
        let flow = r#"{"name":"antigo","agents":false,"steps":[
            {"id":1,"kind":"start","links":{"next":[2]}},
            {"id":2,"kind":"agent","name":"Fazer"}]}"#;
        let body = format!(
            r#"{{"flow":{flow},"request":"frete",
            "places":{{"":{{"dir":"/w/raiz","branch":"enxame/raiz","base":"aaaa"}}}},
            "steps":{{"1":{},"2":{}}},"progress":"running"}}"#,
            step("done", 0),
            step("working", 1)
        );
        let db = Connection::open(&file).unwrap();
        db.execute_batch(
            "CREATE TABLE project (id INTEGER PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL UNIQUE);
             CREATE TABLE task (id INTEGER PRIMARY KEY, project_id INTEGER NOT NULL, title TEXT NOT NULL,
                harness TEXT NOT NULL, dir TEXT NOT NULL, branch TEXT, base_commit TEXT);
             CREATE TABLE flow (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
             CREATE TABLE flow_run (task_id INTEGER PRIMARY KEY REFERENCES task(id) ON DELETE CASCADE,
                body TEXT NOT NULL);
             INSERT INTO project VALUES (1, 'loja', '/tmp/loja');
             INSERT INTO task VALUES (1, 1, 'Antiga', 'fluxo', '/w/raiz', NULL, NULL);",
        )
        .unwrap();
        db.execute("INSERT INTO flow VALUES (7, ?1)", [flow]).unwrap();
        db.execute("INSERT INTO flow_run VALUES (1, ?1)", [&body]).unwrap();
        drop(db);
        for _ in 0..2 {
            let store = Store::open(&file).unwrap();
            assert!(store.flows().unwrap().iter().any(|f| f.id == 7 && f.flow.name == "antigo"));
            let (id, run) = store.runs().unwrap().remove(0);
            assert_eq!((id, run.round(2), run.version), (1, 1, 0));
            assert_eq!(run.steps[&2].dispatch, None);
            assert_eq!(bodies(&store), body, "ler não reescreve o que já está limpo");
        }
    }

    #[test]
    fn an_unreadable_run_stays_intact_and_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let (store, task) = with_task(&dir.path().join("dados.db"));
        let mut newer = ralph_run();
        newer.version = crate::flow::engine::FORMAT + 1;
        for body in ["{pela metade".to_string(), serde_json::to_string(&newer).unwrap()] {
            store.db.execute("DELETE FROM flow_run", []).unwrap();
            store.db.execute("INSERT INTO flow_run VALUES (?1, ?2)", params![task, body]).unwrap();
            assert!(store.runs().unwrap().is_empty());
            assert_eq!(store.unreadable_runs().unwrap()[0].0, task);
            assert_eq!(bodies(&store), body);
        }
    }

    fn with_task(file: &Path) -> (Store, i64) {
        let store = Store::open(file).unwrap();
        let project_id = store.add_project("loja", Path::new("/tmp/loja")).unwrap().id;
        let mut task = Task {
            id: 0,
            project_id,
            title: "Frete".into(),
            harness: "fluxo".into(),
            model: None,
            dir: "/tmp/w".into(),
            branch: None,
            base_commit: None,
        };
        store.add_task(&mut task).unwrap();
        (store, task.id)
    }

    fn ralph_run() -> Run {
        let mut flow = crate::flow::model::ralph();
        flow.step_mut(3).unwrap().text = "sh teste.sh".into();
        let root = Place { dir: "/tmp/w".into(), branch: "b".into(), base: "c".into() };
        Run::new(flow, "pedido".into(), root)
    }

    /// O agente avisa que terminou e o teste falha com esta saída.
    fn fail(run: &mut Run, output: &str) {
        let notice = Notice { outcome: Outcome::Ok, summary: "fiz".into() };
        let round = run.round(2);
        run.on(Event::Notice { step: 2, round, notice, problem: None });
        let round = run.round(3);
        run.on(Event::Command { step: 3, round, code: 1, output: output.into() });
    }

    #[test]
    fn old_databases_gain_the_model_column() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE project (id INTEGER PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL UNIQUE);
             CREATE TABLE task (id INTEGER PRIMARY KEY, project_id INTEGER NOT NULL, title TEXT NOT NULL,
                harness TEXT NOT NULL, dir TEXT NOT NULL, branch TEXT, base_commit TEXT);
             INSERT INTO project VALUES (1, 'loja', '/tmp/loja');
             INSERT INTO task VALUES (1, 1, 'Antiga', 'claude', '/tmp/loja', NULL, NULL);",
        )
        .unwrap();
        let tasks = Store::init(db).unwrap().tasks().unwrap();
        assert_eq!((tasks.len(), tasks[0].title.as_str(), &tasks[0].model), (1, "Antiga", &None));
    }
}
