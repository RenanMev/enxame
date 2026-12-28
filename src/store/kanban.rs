//! O quadro de cada projeto. Um só para todos os worktrees.

use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension as _};

use super::Store;
use crate::kanban::{Board, Card, Column, Note, Role};

pub(super) fn prepare(db: &Connection) -> Result<()> {
    // Desligar guarda tudo: ligar de novo traz o quadro de volta.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS board (
            project_id INTEGER PRIMARY KEY REFERENCES project(id) ON DELETE CASCADE,
            active INTEGER NOT NULL DEFAULT 1,
            last_number INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS board_column (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL REFERENCES board(project_id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            role TEXT NOT NULL DEFAULT '',
            position INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS card (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id INTEGER NOT NULL REFERENCES board(project_id) ON DELETE CASCADE,
            number INTEGER NOT NULL,
            column_id INTEGER NOT NULL REFERENCES board_column(id) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            criteria TEXT NOT NULL,
            suggested_by TEXT,
            task_id INTEGER REFERENCES task(id) ON DELETE SET NULL,
            UNIQUE (project_id, number)
         );
         CREATE TABLE IF NOT EXISTS card_need (
            card_id INTEGER NOT NULL REFERENCES card(id) ON DELETE CASCADE,
            needs INTEGER NOT NULL REFERENCES card(id) ON DELETE CASCADE,
            PRIMARY KEY (card_id, needs)
         );
         CREATE TABLE IF NOT EXISTS card_note (
            id INTEGER PRIMARY KEY,
            card_id INTEGER NOT NULL REFERENCES card(id) ON DELETE CASCADE,
            author TEXT NOT NULL,
            body TEXT NOT NULL,
            at INTEGER NOT NULL DEFAULT (unixepoch())
         );",
    )?;
    Ok(())
}

/// As colunas que vieram com os fluxos. Devolve se elas são novas neste banco.
pub(super) fn link_flows(db: &Connection) -> Result<bool> {
    let has = "SELECT 1 FROM pragma_table_info('card') WHERE name = 'flow_id'";
    if db.prepare(has)?.exists([])? {
        return Ok(false);
    }
    db.execute_batch(
        "ALTER TABLE card ADD COLUMN flow_id INTEGER REFERENCES flow(id) ON DELETE SET NULL;
         ALTER TABLE card ADD COLUMN joined_by INTEGER REFERENCES task(id) ON DELETE SET NULL;",
    )?;
    Ok(true)
}

impl Store {
    /// Liga o quadro; na primeira vez, com as colunas de fábrica.
    pub fn enable_board(&self, project: i64) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let new = tx.execute("INSERT OR IGNORE INTO board (project_id) VALUES (?1)", [project])?;
        if new == 1 {
            for (at, (role, _, name)) in Role::ALL.iter().enumerate() {
                tx.execute(
                    "INSERT INTO board_column (project_id, name, role, position)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![project, name, role.key(), at as i64],
                )?;
            }
        }
        tx.execute("UPDATE board SET active = 1 WHERE project_id = ?1", [project])?;
        Ok(tx.commit()?)
    }

    pub fn disable_board(&self, project: i64) -> Result<()> {
        self.db.execute("UPDATE board SET active = 0 WHERE project_id = ?1", [project])?;
        Ok(())
    }

    /// `None`: a pessoa não ligou o quadro deste projeto.
    pub fn board(&self, project: i64) -> Result<Option<Board>> {
        let on = "SELECT 1 FROM board WHERE project_id = ?1 AND active = 1";
        if !self.db.prepare(on)?.exists([project])? {
            return Ok(None);
        }
        let mut q = self.db.prepare(
            "SELECT id, name, role FROM board_column WHERE project_id = ?1 ORDER BY position, id",
        )?;
        let columns = q.query_map([project], |r| {
            let role: String = r.get(2)?;
            Ok(Column { id: r.get(0)?, name: r.get(1)?, role: Role::from_key(&role) })
        })?;
        let columns = columns.collect::<Result<_, _>>()?;
        let mut q = self.db.prepare(
            "SELECT id, number, column_id, title, body, criteria, suggested_by, task_id,
                    flow_id, joined_by
             FROM card WHERE project_id = ?1 ORDER BY position, id",
        )?;
        let cards = q.query_map([project], |r| {
            Ok(Card {
                id: r.get(0)?,
                number: r.get(1)?,
                column: r.get(2)?,
                title: r.get(3)?,
                body: r.get(4)?,
                criteria: r.get(5)?,
                suggested_by: r.get(6)?,
                task: r.get(7)?,
                flow: r.get(8)?,
                joined: r.get(9)?,
                needs: vec![],
                notes: vec![],
            })
        })?;
        let mut cards: Vec<Card> = cards.collect::<Result<_, _>>()?;
        let mut needs = self.db.prepare(
            "SELECT c.number FROM card_need n JOIN card c ON c.id = n.needs
             WHERE n.card_id = ?1 ORDER BY c.number",
        )?;
        let mut notes = self
            .db
            .prepare("SELECT author, body, at FROM card_note WHERE card_id = ?1 ORDER BY id")?;
        for card in &mut cards {
            card.needs = needs.query_map([card.id], |r| r.get(0))?.collect::<Result<_, _>>()?;
            let read = notes.query_map([card.id], |r| {
                Ok(Note { author: r.get(0)?, body: r.get(1)?, at: r.get(2)? })
            })?;
            card.notes = read.collect::<Result<_, _>>()?;
        }
        Ok(Some(Board { columns, cards, reader: None }))
    }

    /// Grava um cartão novo no fim da coluna dele e devolve o número.
    pub fn add_card(&self, project: i64, card: &Card) -> Result<i64> {
        let tx = self.db.unchecked_transaction()?;
        // Um número apagado não volta: alguém pode ter anotado “#7”.
        let number: i64 = tx.query_row(
            "UPDATE board SET last_number = last_number + 1 WHERE project_id = ?1
             RETURNING last_number",
            [project],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO card (project_id, number, column_id, position, title, body, criteria,
                               suggested_by, flow_id)
             VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(position), 0) + 1 FROM card), ?4, ?5, ?6, ?7,
                     ?8)",
            params![
                project,
                number,
                card.column,
                card.title,
                card.body,
                card.criteria,
                card.suggested_by,
                card.flow
            ],
        )?;
        self.write_needs(project, tx.last_insert_rowid(), &card.needs)?;
        tx.commit()?;
        Ok(number)
    }

    /// O texto e as dependências; a coluna e o terminal mudam por `move_card`.
    pub fn save_card(&self, project: i64, card: &Card) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "UPDATE card SET title = ?2, body = ?3, criteria = ?4, flow_id = ?5 WHERE id = ?1",
            params![card.id, card.title, card.body, card.criteria, card.flow],
        )?;
        self.write_needs(project, card.id, &card.needs)?;
        Ok(tx.commit()?)
    }

    fn write_needs(&self, project: i64, card: i64, needs: &[i64]) -> Result<()> {
        self.db.execute("DELETE FROM card_need WHERE card_id = ?1", [card])?;
        for number in needs {
            self.db.execute(
                "INSERT OR IGNORE INTO card_need (card_id, needs)
                 SELECT ?1, id FROM card WHERE project_id = ?2 AND number = ?3",
                params![card, project, number],
            )?;
        }
        Ok(())
    }

    /// Põe o cartão numa coluna, antes de `before` ou no fim, com o terminal indicado.
    pub fn move_card(
        &self,
        card: i64,
        column: i64,
        before: Option<i64>,
        task: Option<i64>,
    ) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let place: Option<i64> = match before {
            Some(id) => tx
                .query_row("SELECT position FROM card WHERE id = ?1", [id], |r| r.get(0))
                .optional()?,
            None => None,
        };
        let place = match place {
            Some(p) => {
                tx.execute("UPDATE card SET position = position + 1 WHERE position >= ?1", [p])?;
                p
            }
            None => {
                tx.query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM card", [], |r| r.get(0))?
            }
        };
        tx.execute(
            // Fora da coluna, o trabalho pode mudar: a junção de antes deixa de valer.
            "UPDATE card SET column_id = ?2, position = ?3, task_id = ?4,
                    joined_by = CASE WHEN column_id = ?2 THEN joined_by END
             WHERE id = ?1",
            params![card, column, place, task],
        )?;
        Ok(tx.commit()?)
    }

    pub fn note_joined(&self, card: i64, by: i64) -> Result<()> {
        self.db.execute("UPDATE card SET joined_by = ?2 WHERE id = ?1", [card, by])?;
        Ok(())
    }

    pub fn accept_card(&self, card: i64) -> Result<()> {
        self.db.execute("UPDATE card SET suggested_by = NULL WHERE id = ?1", [card])?;
        Ok(())
    }

    pub fn note_card(&self, card: i64, author: &str, body: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO card_note (card_id, author, body) VALUES (?1, ?2, ?3)",
            params![card, author, body],
        )?;
        Ok(())
    }

    pub fn remove_card(&self, card: i64) -> Result<()> {
        self.db.execute("DELETE FROM card WHERE id = ?1", [card])?;
        Ok(())
    }

    /// Grava as colunas na ordem dada; `id` 0 cria. As que o app usa não saem, nem uma
    /// com cartões dentro.
    pub fn save_columns(&self, project: i64, columns: &[Column]) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let old: Vec<(i64, String, String)> = {
            let mut q =
                tx.prepare("SELECT id, name, role FROM board_column WHERE project_id = ?1")?;
            let rows = q.query_map([project], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        for (id, name, role) in &old {
            if columns.iter().any(|c| c.id == *id) {
                continue;
            }
            let used = tx.prepare("SELECT 1 FROM card WHERE column_id = ?1")?.exists([id])?;
            if used || !role.is_empty() {
                bail!("a coluna “{name}” tem tarefas ou é usada pelos agentes");
            }
            tx.execute("DELETE FROM board_column WHERE id = ?1", [id])?;
        }
        for (at, c) in columns.iter().enumerate() {
            if c.id == 0 {
                tx.execute(
                    "INSERT INTO board_column (project_id, name, position) VALUES (?1, ?2, ?3)",
                    params![project, c.name, at as i64],
                )?;
            } else {
                tx.execute(
                    "UPDATE board_column SET name = ?2, position = ?3
                     WHERE id = ?1 AND project_id = ?4",
                    params![c.id, c.name, at as i64, project],
                )?;
            }
        }
        Ok(tx.commit()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Task;
    use std::path::Path;

    fn store() -> (Store, i64) {
        let store = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let project = store.add_project("loja", Path::new("/tmp/loja")).unwrap().id;
        (store, project)
    }

    fn new(b: &Board, title: &str) -> Card {
        let column = b.column_for(Role::Todo).unwrap();
        Card { column, title: title.into(), ..Default::default() }
    }

    fn order(s: &Store, p: i64) -> Vec<i64> {
        s.board(p).unwrap().unwrap().cards.iter().map(|c| c.number).collect()
    }

    #[test]
    fn off_until_enabled_and_kept_when_turned_off() {
        let (s, p) = store();
        assert_eq!(s.board(p).unwrap(), None);
        s.enable_board(p).unwrap();
        let b = s.board(p).unwrap().unwrap();
        assert_eq!(b.columns.len(), 4);
        s.add_card(p, &new(&b, "a")).unwrap();
        s.disable_board(p).unwrap();
        assert_eq!(s.board(p).unwrap(), None);
        s.enable_board(p).unwrap();
        let b = s.board(p).unwrap().unwrap();
        assert_eq!((b.columns.len(), b.cards.len()), (4, 1));
    }

    #[test]
    fn cards_move_and_numbers_never_come_back() {
        let (s, p) = store();
        s.enable_board(p).unwrap();
        let b = s.board(p).unwrap().unwrap();
        for t in ["a", "b", "c"] {
            s.add_card(p, &new(&b, t)).unwrap();
        }
        let b = s.board(p).unwrap().unwrap();
        let id = |n| b.card(n).unwrap().id;
        let todo = b.column_for(Role::Todo).unwrap();
        s.move_card(id(3), todo, Some(id(1)), None).unwrap();
        assert_eq!(order(&s, p), [3, 1, 2]);
        s.move_card(id(3), todo, None, None).unwrap();
        assert_eq!(order(&s, p), [1, 2, 3]);
        s.remove_card(id(3)).unwrap();
        assert_eq!(s.add_card(p, &new(&b, "d")).unwrap(), 4);
        // Cada projeto conta os seus.
        let other = s.add_project("site", Path::new("/tmp/site")).unwrap().id;
        s.enable_board(other).unwrap();
        let theirs = s.board(other).unwrap().unwrap();
        assert_eq!(s.add_card(other, &new(&theirs, "x")).unwrap(), 1);
        assert_eq!(order(&s, p), [1, 2, 4]);
    }

    #[test]
    fn a_removed_terminal_lets_the_card_go() {
        let (s, p) = store();
        s.enable_board(p).unwrap();
        let b = s.board(p).unwrap().unwrap();
        let mut card = new(&b, "a");
        s.add_card(p, &card).unwrap();
        card.needs = vec![1];
        s.add_card(p, &card).unwrap();
        let mut task = Task {
            id: 0,
            project_id: p,
            title: "t".into(),
            harness: "claude".into(),
            model: None,
            dir: "/tmp".into(),
            branch: None,
            base_commit: None,
        };
        s.add_task(&mut task).unwrap();
        let b = s.board(p).unwrap().unwrap();
        let first = b.card(1).unwrap().id;
        s.move_card(first, b.column_for(Role::Doing).unwrap(), None, Some(task.id)).unwrap();
        s.note_card(first, "t", "falta testar").unwrap();
        let b = s.board(p).unwrap().unwrap();
        assert_eq!(b.working_on(task.id).unwrap().number, 1);
        assert_eq!(b.card(2).unwrap().needs, [1]);
        s.remove_task(task.id).unwrap();
        let b = s.board(p).unwrap().unwrap();
        assert_eq!(b.card(1).unwrap().task, None);
        assert_eq!(b.card(1).unwrap().notes[0].body, "falta testar");
        s.remove_card(first).unwrap();
        assert!(s.board(p).unwrap().unwrap().card(2).unwrap().needs.is_empty());
        s.remove_project(p).unwrap();
    }

    #[test]
    fn columns_are_configurable_but_the_agents_ones_stay() {
        let (s, p) = store();
        s.enable_board(p).unwrap();
        let mut columns = s.board(p).unwrap().unwrap().columns;
        columns.swap(0, 1);
        columns[0].name = "Em curso".into();
        columns.push(Column { id: 0, name: "Ideias".into(), role: None });
        s.save_columns(p, &columns).unwrap();
        let mut b = s.board(p).unwrap().unwrap();
        let names: Vec<_> = b.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Em curso", "A fazer", "Revisão", "Feito", "Ideias"]);
        assert_eq!(b.columns[0].role, Some(Role::Doing));
        assert!(s.save_columns(p, &b.columns[1..]).is_err());
        let mut card = new(&b, "a");
        card.column = b.columns[4].id;
        s.add_card(p, &card).unwrap();
        let ideas = b.columns.pop().unwrap();
        assert!(s.save_columns(p, &b.columns).is_err(), "tem cartão dentro");
        assert_eq!(s.board(p).unwrap().unwrap().columns.len(), 5);
        let id = s.board(p).unwrap().unwrap().cards[0].id;
        s.move_card(id, b.columns[0].id, None, None).unwrap();
        s.save_columns(p, &b.columns).unwrap();
        assert!(!s.board(p).unwrap().unwrap().columns.contains(&ideas));
    }

    #[test]
    fn a_card_keeps_its_flow_and_forgets_the_join_when_it_moves() {
        let (s, p) = store();
        s.enable_board(p).unwrap();
        let b = s.board(p).unwrap().unwrap();
        let flow = s.flows().unwrap().iter().find(|f| f.flow.name == "Bug").unwrap().id;
        s.add_card(p, &Card { flow: Some(flow), ..new(&b, "a") }).unwrap();
        let mut t = Task {
            id: 0,
            project_id: p,
            title: "piloto".into(),
            harness: "claude".into(),
            model: None,
            dir: "/tmp/loja".into(),
            branch: None,
            base_commit: None,
        };
        s.add_task(&mut t).unwrap();
        let card = || s.board(p).unwrap().unwrap().cards.remove(0);
        let [review, doing] = [Role::Review, Role::Doing].map(|r| b.column_for(r).unwrap());
        s.move_card(card().id, review, None, None).unwrap();
        s.note_joined(card().id, t.id).unwrap();
        s.move_card(card().id, review, None, None).unwrap();
        assert_eq!((card().flow, card().joined), (Some(flow), Some(t.id)));
        s.move_card(card().id, doing, None, None).unwrap();
        assert_eq!(card().joined, None);
        s.remove_flow(flow).unwrap();
        assert_eq!(card().flow, None);
    }
}
