//! Verificações rodando de verdade num repositório temporário, na janela do app.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui::TestAppContext;

use super::*;
use crate::{
    commands::proof::{standing, Outcome, Reading, Standing},
    ui::shell_tests::{repo, run_git, Home, Window},
};

/// Um projeto com dois terminais, cada um na própria cópia.
struct Place {
    home: Home,
    dirs: [PathBuf; 2],
    ids: [i64; 2],
    project: i64,
}

impl Place {
    fn new() -> Self {
        let home = Home::new();
        let project = home.folder("loja");
        repo(&project);
        std::fs::write(project.join("a.txt"), "um\n").unwrap();
        run_git(&project, &["add", "-A"]);
        let author = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let commit = ["-c", "commit.gpgsign=false", "commit", "-q", "-m", "c"];
        run_git(&project, &[&author[..], &commit[..]].concat());

        let store = home.store();
        let project_id = store.add_project("loja", &project).unwrap().id;
        let base = git::head_commit(&project).unwrap();
        let made = ["um", "dois"].map(|title| {
            let tree = git::create_worktree_at(&project, title, base.clone()).unwrap();
            let mut task = Task {
                id: 0,
                project_id,
                title: title.into(),
                harness: harness::TERMINAL.into(),
                model: None,
                dir: tree.path.clone(),
                branch: Some(tree.branch),
                base_commit: Some(tree.base_commit),
            };
            store.add_task(&mut task).unwrap();
            (tree.path, task.id)
        });
        let ids = [made[0].1, made[1].1];
        Self { home, dirs: made.map(|(dir, _)| dir), ids, project: project_id }
    }

    fn command(&self, line: &str) -> i64 {
        self.home.store().save_command(self.project, None, "Testar", line, true).unwrap()
    }

    fn write(&self, task: usize, body: &str) {
        std::fs::write(self.dirs[task].join("a.txt"), body).unwrap();
    }

    /// Um script fora do repositório, para não contar como mudança.
    fn flag(&self, name: &str) -> PathBuf {
        self.home.root.join(name)
    }
}

fn select(w: &mut Window, task: i64) {
    let ws = w.ws.clone();
    w.cx.update(|window, cx| ws.update(cx, |ws, cx| ws.select_task(task, window, cx)));
}

fn run(w: &mut Window, command: i64, restart: bool) {
    let ws = w.ws.clone();
    w.cx.update(|window, cx| {
        ws.update(cx, |ws, cx| ws.run_command_tab(command, restart, window, cx))
    });
}

/// O que a tela diria deste terminal, com o código lido agora.
fn seen(w: &mut Window, task: i64, command: i64) -> Standing {
    w.read(|ws, _| {
        let task = ws.any_task(task).unwrap();
        let now = read_version(task).map_or(Reading::Unreadable, Reading::At);
        let command = ws.store.command(command).unwrap().unwrap();
        let proof = ws.store.proof(task.id, command.id).unwrap();
        standing(proof.as_ref(), &command, &task.dir, &now)
    })
}

#[track_caller]
fn until(w: &mut Window, what: &str, mut done: impl FnMut(&mut Window) -> bool) {
    let limit = Instant::now() + Duration::from_secs(20);
    loop {
        w.cx.run_until_parked();
        if done(w) {
            return;
        }
        assert!(Instant::now() < limit, "não aconteceu: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[track_caller]
fn wait(w: &mut Window, task: i64, command: i64, want: Standing) {
    until(w, &format!("{want:?}"), |w| seen(w, task, command) == want);
}

/// A palavra que a faixa das Alterações mostra.
#[track_caller]
fn shows(w: &mut Window, command: i64, word: &'static str) {
    let key: &'static str = format!("estado-{command}-{word}").leak();
    until(w, key, |w| {
        w.cx.update(|window, _| window.refresh());
        w.cx.run_until_parked();
        w.cx.debug_bounds(key).is_some()
    });
}

/// O painel aberto lê o código a cada poucos segundos; aqui, na hora.
fn refresh(w: &mut Window) {
    let ws = w.ws.clone();
    w.cx.update(|_, cx| ws.update(cx, |ws, cx| ws.refresh_changes(cx)));
}

fn started(path: &Path) -> impl FnMut(&mut Window) -> bool + '_ {
    move |_| path.exists()
}

#[gpui::test]
fn a_result_belongs_to_the_code_it_ran_on(cx: &mut TestAppContext) {
    let p = Place::new();
    let test = p.command("grep -q dois a.txt");
    let mut w = p.home.open(cx);
    let task = p.ids[0];
    select(&mut w, task);
    assert_eq!(seen(&mut w, task, test), Standing::Missing);
    run(&mut w, test, false);
    wait(&mut w, task, test, Standing::Failed(1));

    p.write(0, "dois\n");
    assert_eq!(seen(&mut w, task, test), Standing::Stale);
    run(&mut w, test, false);
    wait(&mut w, task, test, Standing::Passed);

    // Staged, unstaged e arquivo novo, com o mesmo HEAD.
    run_git(&p.dirs[0], &["add", "-A"]);
    assert_eq!(seen(&mut w, task, test), Standing::Passed);
    p.write(0, "DOIS\n");
    assert_eq!(seen(&mut w, task, test), Standing::Stale);
    run_git(&p.dirs[0], &["add", "-A"]);
    assert_eq!(seen(&mut w, task, test), Standing::Stale);
    p.write(0, "dois\n");
    run_git(&p.dirs[0], &["add", "-A"]);
    assert_eq!(seen(&mut w, task, test), Standing::Passed);
    std::fs::write(p.dirs[0].join("novo.txt"), "x").unwrap();
    assert_eq!(seen(&mut w, task, test), Standing::Stale);
}

#[gpui::test]
fn code_changed_by_the_run_is_not_proved(cx: &mut TestAppContext) {
    let p = Place::new();
    let test = p.command("echo dois > a.txt");
    let mut w = p.home.open(cx);
    let task = p.ids[0];
    select(&mut w, task);
    run(&mut w, test, false);
    wait(&mut w, task, test, Standing::Stale);
    // Nem se o código voltar a ser o do começo.
    p.write(0, "um\n");
    assert_eq!(seen(&mut w, task, test), Standing::Stale);
    // O mesmo comando, agora sem mudar nada, prova.
    p.write(0, "dois\n");
    run(&mut w, test, false);
    wait(&mut w, task, test, Standing::Passed);
}

#[gpui::test]
fn each_terminal_keeps_its_own_result(cx: &mut TestAppContext) {
    let p = Place::new();
    let (on, go) = (p.flag("começou"), p.flag("siga"));
    let line = format!(
        "touch '{}'; while [ ! -e '{}' ]; do sleep 0.02; done; grep -q um a.txt",
        on.display(),
        go.display()
    );
    let test = p.command(&line);
    let mut w = p.home.open(cx);
    let [one, two] = p.ids;
    select(&mut w, one);
    // Pede num terminal e troca para o outro antes de o código ser lido.
    run(&mut w, test, false);
    run(&mut w, test, false);
    select(&mut w, two);
    until(&mut w, "o comando começar", started(&on));
    assert_eq!(w.read(|ws, _| ws.active), Some(two), "não rouba a frente");
    assert_eq!(
        w.read(|ws, cx| (ws.running_commands(one, cx), ws.running_commands(two, cx))),
        (1, 0)
    );
    assert_eq!(seen(&mut w, one, test), Standing::Running);
    assert_eq!(seen(&mut w, two, test), Standing::Missing);
    std::fs::write(&go, "").unwrap();
    wait(&mut w, one, test, Standing::Passed);
    assert_eq!(seen(&mut w, two, test), Standing::Missing);

    p.write(1, "outro\n");
    run(&mut w, test, false);
    wait(&mut w, two, test, Standing::Failed(1));
    assert_eq!(seen(&mut w, one, test), Standing::Passed);
}

#[gpui::test]
fn stopping_never_counts_as_a_result(cx: &mut TestAppContext) {
    let p = Place::new();
    let on = p.flag("começou");
    // Trata o Ctrl C e sai com 0, como muitos programas.
    let line = format!("trap 'exit 0' INT; touch '{}'; while :; do sleep 0.02; done", on.display());
    let test = p.command(&line);
    let mut w = p.home.open(cx);
    let task = p.ids[0];
    select(&mut w, task);
    let begin = |w: &mut Window, restart| {
        std::fs::remove_file(&on).ok();
        run(w, test, restart);
        until(w, "o comando começar", started(&on));
        assert_eq!(seen(w, task, test), Standing::Running);
    };
    begin(&mut w, false);
    w.keys("ctrl-c");
    wait(&mut w, task, test, Standing::Interrupted);

    // Reiniciar troca a execução; fechar a aba interrompe.
    begin(&mut w, false);
    begin(&mut w, true);
    assert_eq!(w.read(|ws, _| ws.commands.proofs.len()), 1);
    let ws = w.ws.clone();
    w.cx.update(|window, cx| {
        ws.update(cx, |ws, cx| {
            let at = ws.command_tab(test).unwrap().0;
            ws.close_tab(at, window, cx)
        })
    });
    assert_eq!(seen(&mut w, task, test), Standing::Interrupted);

    begin(&mut w, false);
    w.cx.update(|window, cx| ws.update(cx, |ws, cx| ws.archive(task, window, cx)));
    assert_eq!(seen(&mut w, task, test), Standing::Interrupted);
}

#[gpui::test]
fn killed_or_missing_commands_do_not_pass(cx: &mut TestAppContext) {
    let p = Place::new();
    let missing = p.command("comando-que-nao-existe");
    let killed = p.command("sh -c 'kill -TERM $$'; exit $?");
    let mut w = p.home.open(cx);
    let task = p.ids[0];
    select(&mut w, task);
    run(&mut w, missing, false);
    wait(&mut w, task, missing, Standing::Failed(127));
    run(&mut w, killed, false);
    wait(&mut w, task, killed, Standing::Interrupted);
    // A pasta sumiu: o comando nem abre, e a prova antiga não fica no lugar.
    std::fs::remove_dir_all(&p.dirs[0]).unwrap();
    run(&mut w, missing, false);
    until(&mut w, "o aviso", |w| w.read(|ws, _| ws.toast.as_ref().is_some_and(|t| t.error)));
    assert_ne!(seen(&mut w, task, missing), Standing::Passed);
}

#[gpui::test]
fn only_marked_commands_leave_a_proof(cx: &mut TestAppContext) {
    let p = Place::new();
    let test = p.home.store().save_command(p.project, None, "Rodar", "true", false).unwrap();
    let mut w = p.home.open(cx);
    select(&mut w, p.ids[0]);
    run(&mut w, test, false);
    until(&mut w, "o comando terminar", |w| {
        w.read(|ws, cx| ws.command_tab(test).is_some_and(|(_, v)| !running(&v, cx)))
    });
    assert_eq!(seen(&mut w, p.ids[0], test), Standing::Missing);
}

#[gpui::test]
fn reopening_the_app_keeps_results(cx: &mut TestAppContext) {
    let p = Place::new();
    let test = p.command("true");
    let [one, two] = p.ids;
    {
        let mut w = p.home.open(cx);
        select(&mut w, one);
        run(&mut w, test, false);
        wait(&mut w, one, test, Standing::Passed);
    }
    // O outro ficou no meio, como quando o app cai.
    let store = p.home.store();
    let command = store.command(test).unwrap().unwrap();
    store.start_proof(two, &command, &p.dirs[1], None).unwrap();
    assert_eq!(store.proof(two, test).unwrap().unwrap().outcome, Outcome::Running);

    let mut w = p.home.open(cx);
    assert_eq!(seen(&mut w, one, test), Standing::Passed);
    assert_eq!(seen(&mut w, two, test), Standing::Interrupted);
    p.write(0, "dois\n");
    assert_eq!(seen(&mut w, one, test), Standing::Stale);
}

#[gpui::test]
fn the_changes_panel_shows_every_state(cx: &mut TestAppContext) {
    let p = Place::new();
    let (on, go) = (p.flag("começou"), p.flag("siga"));
    let line = format!(
        "touch '{}'; while [ ! -e '{}' ]; do sleep 0.02; done; ! grep -q ruim a.txt",
        on.display(),
        go.display()
    );
    let test = p.command(&line);
    let button: &'static str = format!("verificar-{test}").leak();
    let mut w = p.home.open(cx);
    let [one, two] = p.ids;
    select(&mut w, one);
    if !w.read(|ws, _| ws.changes_open) {
        w.keys("ctrl-shift-d");
    }
    // Aparece mesmo sem nenhum arquivo mudado.
    shows(&mut w, test, "ausente");
    w.click(button);
    until(&mut w, "o comando começar", started(&on));
    shows(&mut w, test, "rodando");
    select(&mut w, two);
    shows(&mut w, test, "ausente");
    std::fs::write(&go, "").unwrap();
    wait(&mut w, one, test, Standing::Passed);
    shows(&mut w, test, "ausente");
    select(&mut w, one);
    shows(&mut w, test, "passou");

    // Mesma contagem de linhas: a lista de arquivos fica igual e o estado muda.
    p.write(0, "dois\n");
    refresh(&mut w);
    shows(&mut w, test, "desatualizado");
    w.click(button);
    shows(&mut w, test, "passou");
    let files = |w: &mut Window| w.read(|ws, _| ws.changes.files.clone().unwrap().unwrap());
    let before = files(&mut w);
    p.write(0, "ruim\n");
    refresh(&mut w);
    shows(&mut w, test, "desatualizado");
    assert_eq!(files(&mut w), before);
    w.click(button);
    shows(&mut w, test, "falhou");

    std::fs::remove_file(&go).unwrap();
    std::fs::remove_file(&on).unwrap();
    w.click(button);
    until(&mut w, "o comando começar", started(&on));
    // O bash às vezes engole o Ctrl C entre um sleep e outro: insiste, como a pessoa faria.
    until(&mut w, "o comando parar", |w| {
        let state = seen(w, one, test);
        if state == Standing::Running {
            w.keys("ctrl-c");
        }
        state == Standing::Interrupted
    });
    shows(&mut w, test, "interrompido");
}

#[gpui::test]
fn the_form_marks_a_command_as_a_check(cx: &mut TestAppContext) {
    let p = Place::new();
    let test = p.home.store().save_command(p.project, None, "Testar", "true", false).unwrap();
    let mut w = p.home.open(cx);
    select(&mut w, p.ids[0]);
    if !w.read(|ws, _| ws.changes_open) {
        w.keys("ctrl-shift-d");
    }
    until(&mut w, "o convite", |w| w.cx.debug_bounds("escolher-verificacao").is_some());
    w.click("escolher-verificacao");
    let ws = w.ws.clone();
    w.cx.update(|window, cx| {
        ws.update(cx, |ws, cx| ws.edit_command(Some(test), "Testar", "true", false, window, cx))
    });
    w.cx.run_until_parked();
    w.click("verifica-o-codigo");
    w.cx.update(|window, cx| ws.update(cx, |ws, cx| ws.save_command_form(false, window, cx)));
    assert!(w.read(|ws, _| ws.store.command(test).unwrap().unwrap().verify));
    shows(&mut w, test, "ausente");
}
