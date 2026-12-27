//! Quais terminais um agente abriu, com a confirmação da pessoa.

use anyhow::Result;
use rusqlite::{params, Connection};

use super::Store;

pub(super) fn prepare(db: &Connection) -> Result<()> {
    // Sem quem abriu, o terminal continua marcado: o número pode passar a outro.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS opened_by (
            task_id INTEGER PRIMARY KEY REFERENCES task(id) ON DELETE CASCADE,
            opener INTEGER REFERENCES task(id) ON DELETE SET NULL
        );",
    )?;
    Ok(())
}

impl Store {
    pub fn note_opened(&self, task: i64, opener: i64) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO opened_by (task_id, opener) VALUES (?1, ?2)",
            params![task, opener],
        )?;
        Ok(())
    }

    pub fn was_opened_by_agent(&self, task: i64) -> Result<bool> {
        Ok(self.db.prepare("SELECT 1 FROM opened_by WHERE task_id = ?1")?.exists([task])?)
    }

    /// Quantos terminais que ele abriu continuam na lista.
    pub fn opened_count(&self, opener: i64) -> Result<usize> {
        let count: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM opened_by o JOIN task t ON t.id = o.task_id
             WHERE o.opener = ?1 AND t.archived = 0",
            [opener],
            |r| r.get(0),
        )?;
        Ok(count as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Task;
    use std::path::Path;

    #[test]
    fn a_reused_number_does_not_inherit_what_was_opened() {
        let store = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let project_id = store.add_project("loja", Path::new("/tmp/loja")).unwrap().id;
        let add = || {
            let mut t = Task {
                id: 0,
                project_id,
                title: "a".into(),
                harness: "claude".into(),
                model: None,
                dir: "/tmp/loja".into(),
                branch: None,
                base_commit: None,
            };
            store.add_task(&mut t).unwrap();
            t.id
        };
        let (child, opener) = (add(), add());
        store.note_opened(child, opener).unwrap();
        assert_eq!(store.opened_count(opener).unwrap(), 1);
        store.remove_task(opener).unwrap();
        assert_eq!(add(), opener, "o SQLite reaproveita o número");
        assert_eq!(store.opened_count(opener).unwrap(), 0);
        assert!(store.was_opened_by_agent(child).unwrap());
        assert!(!store.was_opened_by_agent(opener).unwrap());
    }
}
