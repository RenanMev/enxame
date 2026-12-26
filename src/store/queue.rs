//! A fila de pedidos de cada tarefa, gravada no mesmo banco.

use anyhow::Result;
use rusqlite::{params, Connection};

use super::Store;

pub(super) fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS queue (
            id INTEGER PRIMARY KEY,
            task_id INTEGER NOT NULL REFERENCES task(id) ON DELETE CASCADE,
            body TEXT NOT NULL
        );",
    )?;
    Ok(())
}

impl Store {
    /// `(tarefa, id, texto)`, na ordem em que entraram.
    pub fn queued(&self) -> Result<Vec<(i64, i64, String)>> {
        let mut q = self.db.prepare("SELECT task_id, id, body FROM queue ORDER BY id")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn enqueue(&self, task: i64, body: &str) -> Result<i64> {
        self.db
            .execute("INSERT INTO queue (task_id, body) VALUES (?1, ?2)", params![task, body])?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn edit_queued(&self, id: i64, body: &str) -> Result<()> {
        self.db.execute("UPDATE queue SET body = ?2 WHERE id = ?1", params![id, body])?;
        Ok(())
    }

    pub fn dequeue(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM queue WHERE id = ?1", [id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Task;

    #[test]
    fn queue_survives_reopening_and_follows_the_task() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dados.db");
        let store = Store::open(&file).unwrap();
        let p = store.add_project("loja", std::path::Path::new("/tmp/loja")).unwrap();
        let mut t = Task {
            id: 0,
            project_id: p.id,
            title: "a".into(),
            harness: "codex".into(),
            model: None,
            dir: "/tmp/w".into(),
            branch: None,
            base_commit: None,
        };
        store.add_task(&mut t).unwrap();
        let a = store.enqueue(t.id, "primeiro").unwrap();
        let b = store.enqueue(t.id, "segundo\ncom linha").unwrap();
        store.edit_queued(a, "primeiro, revisto").unwrap();
        drop(store);
        let store = Store::open(&file).unwrap();
        let queue = store.queued().unwrap();
        assert_eq!(
            queue,
            [(t.id, a, "primeiro, revisto".into()), (t.id, b, "segundo\ncom linha".into())]
        );
        store.dequeue(a).unwrap();
        assert_eq!(store.queued().unwrap().len(), 1);
        store.remove_task(t.id).unwrap();
        assert!(store.queued().unwrap().is_empty());
    }
}
