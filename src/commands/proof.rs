//! A prova: o resultado de um comando de verificação ligado ao código que ele examinou.
//! Só o código de saída decide, e a saída do comando nunca é guardada.

use std::path::Path;

use anyhow::Result;
use rusqlite::{params, OptionalExtension as _};

use super::Command;
use crate::{git::Version, store::Store};

/// O que o banco guarda. “Ausente” é não haver linha, e “desatualizado” se calcula na hora
/// de mostrar, porque depende do código de agora.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Running,
    Passed,
    Failed(i32),
    Interrupted,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Proof {
    /// O comando como estava escrito quando rodou.
    pub line: String,
    pub dir: String,
    /// `None`: o código mudou durante a execução, ou não deu para ler.
    pub version: Option<Version>,
    pub outcome: Outcome,
}

/// O que se sabe do código de agora.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Reading {
    #[default]
    Pending,
    Unreadable,
    At(Version),
}

/// O que a tela mostra.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Missing,
    /// Há um resultado, mas ainda não se sabe se vale para o código de agora.
    Checking,
    Running,
    Passed,
    Failed(i32),
    Interrupted,
    Stale,
}

pub fn standing(proof: Option<&Proof>, command: &Command, dir: &Path, now: &Reading) -> Standing {
    let Some(proof) = proof else { return Standing::Missing };
    let result = match proof.outcome {
        Outcome::Running => return Standing::Running,
        Outcome::Interrupted => return Standing::Interrupted,
        Outcome::Passed => Standing::Passed,
        Outcome::Failed(code) => Standing::Failed(code),
    };
    let Some(version) = &proof.version else { return Standing::Stale };
    if proof.line != command.line || proof.dir != dir.to_string_lossy() {
        return Standing::Stale;
    }
    match now {
        Reading::Pending => Standing::Checking,
        Reading::At(now) if now == version => result,
        _ => Standing::Stale,
    }
}

pub(crate) fn prepare(db: &rusqlite::Connection) -> Result<()> {
    let marked = db
        .prepare("SELECT 1 FROM pragma_table_info('command') WHERE name = 'verify'")?
        .exists([])?;
    if !marked {
        db.execute_batch("ALTER TABLE command ADD COLUMN verify INTEGER NOT NULL DEFAULT 0;")?;
    }
    // Com AUTOINCREMENT o número de uma execução nunca volta: um resultado atrasado não
    // encontra a linha de outra.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS proof (
            run INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id INTEGER NOT NULL REFERENCES task(id) ON DELETE CASCADE,
            command_id INTEGER NOT NULL REFERENCES command(id) ON DELETE CASCADE,
            line TEXT NOT NULL,
            dir TEXT NOT NULL,
            base TEXT,
            version TEXT,
            state TEXT NOT NULL,
            code INTEGER,
            at INTEGER NOT NULL DEFAULT (unixepoch()),
            UNIQUE(task_id, command_id)
         );",
    )?;
    Ok(())
}

impl Store {
    pub fn proof(&self, task: i64, command: i64) -> Result<Option<Proof>> {
        let found = self
            .db
            .query_row(
                "SELECT line, dir, base, version, state, code FROM proof
                 WHERE task_id = ?1 AND command_id = ?2",
                [task, command],
                |r| {
                    let version: (Option<String>, Option<String>) = (r.get(2)?, r.get(3)?);
                    let code: Option<i32> = r.get(5)?;
                    let outcome = match (r.get::<_, String>(4)?.as_str(), code) {
                        ("rodando", _) => Outcome::Running,
                        ("passou", Some(0)) => Outcome::Passed,
                        ("falhou", code) => Outcome::Failed(code.unwrap_or(-1)),
                        _ => Outcome::Interrupted,
                    };
                    Ok(Proof {
                        line: r.get(0)?,
                        dir: r.get(1)?,
                        version: version
                            .0
                            .zip(version.1)
                            .map(|(base, hash)| Version { base, hash }),
                        outcome,
                    })
                },
            )
            .optional()?;
        Ok(found)
    }

    /// Toma o lugar da prova anterior do mesmo terminal e comando. Devolve o número da
    /// execução.
    pub fn start_proof(
        &self,
        task: i64,
        command: &Command,
        dir: &Path,
        version: Option<&Version>,
    ) -> Result<i64> {
        self.db.execute(
            "INSERT OR REPLACE INTO proof (task_id, command_id, line, dir, base, version, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'rodando')",
            params![
                task,
                command.id,
                command.line,
                dir.to_string_lossy(),
                version.map(|v| &v.base),
                version.map(|v| &v.hash)
            ],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    /// O processo saiu sozinho. `now` é o código depois disso: se não for o do começo, o
    /// resultado não vale para versão nenhuma. Sem efeito se a execução já foi trocada.
    pub fn finish_proof(&self, run: i64, code: i32, now: Option<&Version>) -> Result<()> {
        self.db.execute(
            "UPDATE proof SET state = ?2, code = ?3, at = unixepoch(),
                version = CASE WHEN base = ?4 AND version = ?5 THEN version END
             WHERE run = ?1 AND state = 'rodando'",
            params![
                run,
                if code == 0 { "passou" } else { "falhou" },
                code,
                now.map(|v| &v.base),
                now.map(|v| &v.hash)
            ],
        )?;
        Ok(())
    }

    pub fn interrupt_proof(&self, run: i64) -> Result<()> {
        self.db.execute(
            "UPDATE proof SET state = 'interrompido', at = unixepoch()
             WHERE run = ?1 AND state = 'rodando'",
            [run],
        )?;
        Ok(())
    }

    /// Ao abrir o app: o que rodava morreu com ele.
    pub fn interrupt_proofs(&self) -> Result<()> {
        self.db.execute("UPDATE proof SET state = 'interrompido' WHERE state = 'rodando'", [])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Task;

    fn version(hash: &str) -> Version {
        Version { base: "base".into(), hash: hash.into() }
    }

    fn task(store: &Store, project_id: i64) -> i64 {
        let mut task = Task {
            id: 0,
            project_id,
            title: "T".into(),
            harness: "terminal".into(),
            model: None,
            dir: "/a".into(),
            branch: None,
            base_commit: None,
        };
        store.add_task(&mut task).unwrap();
        task.id
    }

    struct Fixture {
        dir: tempfile::TempDir,
        store: Store,
        command: Command,
        tasks: [i64; 2],
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(&dir.path().join("d.db")).unwrap();
            let project = store.add_project("a", Path::new("/a")).unwrap().id;
            let id = store.save_command(project, None, "Testar", "make test", true).unwrap();
            let command = store.command(id).unwrap().unwrap();
            let tasks = [task(&store, project), task(&store, project)];
            Self { dir, store, command, tasks }
        }

        fn start(&self, task: usize, hash: &str) -> i64 {
            let v = version(hash);
            self.store
                .start_proof(self.tasks[task], &self.command, Path::new("/a"), Some(&v))
                .unwrap()
        }

        fn at(&self, task: usize, now: &Reading) -> Standing {
            let proof = self.store.proof(self.tasks[task], self.command.id).unwrap();
            standing(proof.as_ref(), &self.command, Path::new("/a"), now)
        }
    }

    #[test]
    fn a_result_is_only_worth_for_the_code_it_saw() {
        let mut f = Fixture::new();
        let (one, two) = (Reading::At(version("1")), Reading::At(version("2")));
        assert_eq!(f.at(0, &one), Standing::Missing);
        let run = f.start(0, "1");
        assert_eq!(f.at(0, &one), Standing::Running);
        f.store.finish_proof(run, 0, Some(&version("1"))).unwrap();
        assert_eq!(f.at(0, &one), Standing::Passed);
        assert_eq!(f.at(0, &two), Standing::Stale);
        assert_eq!(f.at(0, &Reading::Pending), Standing::Checking);
        assert_eq!(f.at(0, &Reading::Unreadable), Standing::Stale);
        let other_base = Version { base: "outra".into(), hash: "1".into() };
        assert_eq!(f.at(0, &Reading::At(other_base)), Standing::Stale);
        assert_eq!(f.at(1, &one), Standing::Missing, "o outro terminal não ganha a prova");

        let run = f.start(0, "1");
        f.store.finish_proof(run, 127, Some(&version("1"))).unwrap();
        assert_eq!(f.at(0, &one), Standing::Failed(127));

        // Editar o comando também tira o valor do resultado.
        f.command.line = "true".into();
        assert_eq!(f.at(0, &one), Standing::Stale);
    }

    #[test]
    fn code_changed_during_the_run_is_never_proved() {
        let f = Fixture::new();
        for end in [Some(version("2")), None] {
            let run = f.start(0, "1");
            f.store.finish_proof(run, 0, end.as_ref()).unwrap();
            // Nem a versão nova, nem a antiga se ela voltar.
            for now in ["1", "2"] {
                assert_eq!(f.at(0, &Reading::At(version(now))), Standing::Stale);
            }
        }
        // O começo ilegível também não prova nada.
        let run = f.store.start_proof(f.tasks[0], &f.command, Path::new("/a"), None).unwrap();
        f.store.finish_proof(run, 0, Some(&version("1"))).unwrap();
        assert_eq!(f.at(0, &Reading::At(version("1"))), Standing::Stale);
    }

    #[test]
    fn late_results_do_not_touch_another_run() {
        let f = Fixture::new();
        let one = Reading::At(version("1"));
        let old = f.start(0, "1");
        let other = f.start(1, "1");
        let new = f.start(0, "1");
        assert!(old != new && other != new);
        f.store.finish_proof(old, 0, Some(&version("1"))).unwrap();
        assert_eq!((f.at(0, &one), f.at(1, &one)), (Standing::Running, Standing::Running));
        f.store.interrupt_proof(new).unwrap();
        f.store.finish_proof(new, 0, Some(&version("1"))).unwrap();
        assert_eq!((f.at(0, &one), f.at(1, &one)), (Standing::Interrupted, Standing::Running));

        // O número de um terminal apagado volta; a prova dele e a execução, não.
        let last = f.tasks[1];
        let project = f.store.projects().unwrap()[0].id;
        f.store.remove_task(last).unwrap();
        assert_eq!(task(&f.store, project), last, "o SQLite repete o número");
        assert_eq!(f.at(1, &one), Standing::Missing);
        assert!(f.start(1, "1") > new);
        f.store.finish_proof(other, 0, Some(&version("1"))).unwrap();
        assert_eq!(f.at(1, &one), Standing::Running);
    }

    #[test]
    fn reopening_keeps_the_link_and_ends_what_was_running() {
        let f = Fixture::new();
        let run = f.start(0, "1");
        f.store.finish_proof(run, 0, Some(&version("1"))).unwrap();
        f.start(1, "1");
        let Fixture { dir, store, command, tasks } = f;
        drop(store);
        let store = Store::open(&dir.path().join("d.db")).unwrap();
        store.interrupt_proofs().unwrap();
        let expected = Proof {
            line: "make test".into(),
            dir: "/a".into(),
            version: Some(version("1")),
            outcome: Outcome::Passed,
        };
        assert_eq!(store.proof(tasks[0], command.id).unwrap(), Some(expected));
        let other = store.proof(tasks[1], command.id).unwrap().unwrap();
        assert_eq!(other.outcome, Outcome::Interrupted);
        // Deixar de ser verificação, ou ser apagado, leva as provas junto.
        let project = store.projects().unwrap()[0].id;
        store.save_command(project, Some(command.id), "Testar", "make test", false).unwrap();
        assert_eq!(store.proof(tasks[0], command.id).unwrap(), None);
        store.start_proof(tasks[0], &command, Path::new("/a"), None).unwrap();
        store.remove_command(command.id).unwrap();
        assert_eq!(store.proof(tasks[0], command.id).unwrap(), None);
    }

    #[test]
    fn old_databases_gain_the_mark_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("d.db");
        let store = Store::open(&file).unwrap();
        let project = store.add_project("a", Path::new("/a")).unwrap().id;
        store
            .db
            .execute_batch(&format!(
                "DROP TABLE proof; DROP TABLE command;
                 CREATE TABLE command (id INTEGER PRIMARY KEY, project_id INTEGER NOT NULL
                    REFERENCES project(id) ON DELETE CASCADE, name TEXT NOT NULL, line TEXT NOT NULL);
                 INSERT INTO command VALUES (1, {project}, 'Testar', 'make test');"
            ))
            .unwrap();
        drop(store);
        for _ in 0..2 {
            let store = Store::open(&file).unwrap();
            let command = store.command(1).unwrap().unwrap();
            assert_eq!((command.name.as_str(), command.verify), ("Testar", false));
        }
    }
}
