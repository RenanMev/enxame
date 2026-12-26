//! Grupos de comparação e pedidos salvos. Em tabelas próprias: a `Task` não muda.

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::{params, Connection};

use super::Store;

#[derive(Clone, Debug, PartialEq)]
pub struct SavedPrompt {
    pub id: i64,
    pub name: String,
    pub body: String,
}

/// A qual grupo cada tarefa pertence e qual tentativa ficou em cada grupo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Groups {
    pub of: HashMap<i64, i64>,
    pub chosen: HashMap<i64, i64>,
}

const FACTORY: [(&str, &str); 4] = [
    (
        "Revisar",
        "Revise as alterações desta branch. Aponte erros, riscos e o que falta testar, do mais \
         grave para o menos grave. Não mude nada sem eu pedir.",
    ),
    (
        "Escrever testes",
        "Escreva testes para o que mudou nesta branch, incluindo os casos de borda e de erro. \
         Rode os testes e diga o resultado.",
    ),
    (
        "Corrigir o CI",
        "O CI está falhando. Descubra qual passo quebra, reproduza aqui, corrija a causa e rode de \
         novo até passar. Não desligue testes para passar.",
    ),
    (
        "Explicar o projeto",
        "Explique este projeto: o que faz, como está organizado, como rodar e testar, e por onde \
         começar a ler. Não mude nenhum arquivo.",
    ),
];

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS compare_group (id INTEGER PRIMARY KEY, chosen INTEGER);
         CREATE TABLE IF NOT EXISTS compare_member (
            task_id INTEGER PRIMARY KEY REFERENCES task(id) ON DELETE CASCADE,
            group_id INTEGER NOT NULL REFERENCES compare_group(id) ON DELETE CASCADE
         );",
    )?;
    let has_prompts = db
        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'prompt'")?
        .exists([])?;
    if !has_prompts {
        // Numa transação: a tabela não pode existir sem os de fábrica.
        let tx = db.unchecked_transaction()?;
        tx.execute_batch(
            "CREATE TABLE prompt (id INTEGER PRIMARY KEY, name TEXT NOT NULL, body TEXT NOT NULL);",
        )?;
        for (name, body) in FACTORY {
            tx.execute("INSERT INTO prompt (name, body) VALUES (?1, ?2)", params![name, body])?;
        }
        tx.commit()?;
    }
    Ok(())
}

impl Store {
    pub fn add_group(&self, tasks: &[i64]) -> Result<i64> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute("INSERT INTO compare_group DEFAULT VALUES", [])?;
        let group = tx.last_insert_rowid();
        for task in tasks {
            tx.execute(
                "INSERT OR REPLACE INTO compare_member (task_id, group_id) VALUES (?1, ?2)",
                params![task, group],
            )?;
        }
        tx.commit()?;
        Ok(group)
    }

    pub fn choose(&self, group: i64, task: i64) -> Result<()> {
        self.db
            .execute("UPDATE compare_group SET chosen = ?2 WHERE id = ?1", params![group, task])?;
        Ok(())
    }

    pub fn groups(&self) -> Result<Groups> {
        let mut out = Groups::default();
        let mut q = self.db.prepare("SELECT task_id, group_id FROM compare_member")?;
        for row in q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (task, group) = row?;
            out.of.insert(task, group);
        }
        // Uma escolha cuja tarefa foi removida não vale para quem herdar o número.
        let mut q = self.db.prepare(
            "SELECT g.id, g.chosen FROM compare_group g
             JOIN compare_member m ON m.task_id = g.chosen AND m.group_id = g.id",
        )?;
        for row in q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (group, task) = row?;
            out.chosen.insert(group, task);
        }
        Ok(out)
    }

    pub fn prompts(&self) -> Result<Vec<SavedPrompt>> {
        let mut q = self.db.prepare("SELECT id, name, body FROM prompt ORDER BY id")?;
        let rows = q.query_map([], |r| {
            Ok(SavedPrompt { id: r.get(0)?, name: r.get(1)?, body: r.get(2)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Sem `id`, cria.
    pub fn save_prompt(&self, id: Option<i64>, name: &str, body: &str) -> Result<i64> {
        match id {
            Some(id) => {
                self.db.execute(
                    "UPDATE prompt SET name = ?2, body = ?3 WHERE id = ?1",
                    params![id, name, body],
                )?;
                Ok(id)
            }
            None => {
                self.db.execute(
                    "INSERT INTO prompt (name, body) VALUES (?1, ?2)",
                    params![name, body],
                )?;
                Ok(self.db.last_insert_rowid())
            }
        }
    }

    pub fn remove_prompt(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM prompt WHERE id = ?1", [id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::store::Task;

    #[test]
    fn factory_prompts_come_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dados.db");
        let store = Store::open(&file).unwrap();
        let all = store.prompts().unwrap();
        assert_eq!(all.len(), 4);
        for p in &all {
            store.remove_prompt(p.id).unwrap();
        }
        drop(store);
        let store = Store::open(&file).unwrap();
        assert!(store.prompts().unwrap().is_empty(), "o que foi apagado não volta");
        let id = store.save_prompt(None, "Meu", "faça").unwrap();
        store.save_prompt(Some(id), "Meu 2", "faça já").unwrap();
        assert_eq!(
            store.prompts().unwrap(),
            vec![SavedPrompt { id, name: "Meu 2".into(), body: "faça já".into() }]
        );
    }

    #[test]
    fn removing_a_task_keeps_the_group() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dados.db");
        let store = Store::open(&file).unwrap();
        let p = store.add_project("loja", Path::new("/tmp/loja")).unwrap();
        let ids: Vec<i64> = ["claude", "codex", "gemini"]
            .into_iter()
            .map(|h| {
                let mut t = Task {
                    id: 0,
                    project_id: p.id,
                    title: h.into(),
                    harness: h.into(),
                    model: None,
                    dir: "/tmp/w".into(),
                    branch: None,
                    base_commit: None,
                };
                store.add_task(&mut t).unwrap();
                t.id
            })
            .collect();
        let group = store.add_group(&ids).unwrap();
        store.choose(group, ids[1]).unwrap();
        drop(store);
        let store = Store::open(&file).unwrap();
        assert_eq!(store.groups().unwrap().chosen.get(&group), Some(&ids[1]));
        store.remove_task(ids[1]).unwrap();
        let groups = store.groups().unwrap();
        assert_eq!(groups.of.len(), 2);
        assert!(groups.chosen.is_empty());
        store.remove_project(p.id).unwrap();
        assert!(store.groups().unwrap().of.is_empty());
    }
}
