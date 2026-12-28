//! Quais terminais um agente abriu, com a confirmação da pessoa.

use std::collections::HashMap;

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

    /// Cada terminal aberto por um agente, e quem o abriu.
    pub fn openers(&self) -> Result<HashMap<i64, i64>> {
        let mut q =
            self.db.prepare("SELECT task_id, opener FROM opened_by WHERE opener IS NOT NULL")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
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
        assert_eq!(store.openers().unwrap(), HashMap::from([(child, opener)]));
        store.remove_task(opener).unwrap();
        assert_eq!(add(), opener, "o SQLite reaproveita o número");
        assert!(store.openers().unwrap().is_empty());
        assert!(store.was_opened_by_agent(child).unwrap());
        assert!(!store.was_opened_by_agent(opener).unwrap());
    }
}
