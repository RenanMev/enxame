//! Reabrir o app com um fluxo no meio. Um programa falso faz o papel do agente.

use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

use gpui::TestAppContext;

use super::shell_tests::{repo, Home, Window};
use crate::{
    flow::{
        engine::{Event, Progress, Run},
        model::ralph,
        work::Site,
    },
    git, harness,
};

struct Lab {
    home: Home,
    dir: PathBuf,
}

/// Um Ralph gravado com o agente trabalhando, 40 s de prazo gastos e o app fechado.
fn lab() -> Lab {
    let home = Home::new();
    let project = home.folder("loja");
    repo(&project);
    let log = home.root.join("registro");
    let program = home.folder("bin").join("claude");
    let script = format!("#!/bin/sh\necho agente >> '{}'\nexec sleep 60\n", log.display());
    // Escrito por outro processo, para nenhum `fork` paralelo herdar o arquivo aberto.
    let write = "printf %s \"$1\" > \"$0\" && chmod 755 \"$0\"";
    let done = Command::new("sh").args(["-c", write]).arg(&program).arg(script).status();
    assert!(done.unwrap().success());
    let saved = serde_json::json!([{ "id": "claude", "command": program }]);
    std::fs::write(home.folder("config").join("harnesses.json"), saved.to_string()).unwrap();

    let head = git::head_commit(&project).unwrap();
    let site =
        Site { repo: project.clone(), setup: String::new(), approved: None, projects: vec![] };
    let place = site.root("frete", &head, &git::Cancel::default()).unwrap();
    let dir = place.dir.clone();
    let mut flow = ralph();
    flow.step_mut(2).unwrap().harness = "claude".into();
    flow.step_mut(3).unwrap().text = format!("echo teste >> '{}'; sleep 60", log.display());
    let mut run = Run::new(flow, "x".into(), place);
    run.start();
    run.note_head(2, Some(head));
    run.on(Event::Sent { step: 2, round: 1, process: None });
    run.on(Event::Clock { ran: Duration::from_secs(40) });
    home.task(&project, &dir, harness::FLOW);
    home.store().save_run(1, &run).unwrap();
    Lab { home, dir }
}

impl Lab {
    fn log(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.home.root.join("registro")).unwrap_or_default();
        text.lines().map(Into::into).collect()
    }

    #[track_caller]
    fn wait_log(&self, w: &mut Window, want: &[&str]) {
        let limit = Instant::now() + Duration::from_secs(20);
        while self.log() != want {
            assert!(Instant::now() < limit, "{:?}", self.log());
            w.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn open<'a>(&self, cx: &'a mut TestAppContext) -> Window<'a> {
        let w = self.home.open(cx);
        let ws = w.ws.clone();
        w.cx.update(|window, cx| ws.update(cx, |ws, cx| ws.select_task(1, window, cx)));
        w.cx.run_until_parked();
        w
    }
}

fn progress(w: &mut Window) -> Progress {
    w.read(|ws, _| ws.runs[&1].run.progress)
}

#[gpui::test]
fn opening_starts_nothing_and_resuming_starts_one_agent(cx: &mut TestAppContext) {
    let lab = lab();
    let mut w = lab.open(cx);
    assert_eq!((progress(&mut w), lab.log().len()), (Progress::Paused, 0));
    w.click("retomar-fluxo");
    lab.wait_log(&mut w, &["agente"]);
    let saved = lab.home.store().runs().unwrap().remove(0).1;
    let sent = saved.steps[&2].dispatch.clone().unwrap();
    assert!(sent.sent && sent.process.is_some() && saved.spent_ms >= 40_000);
    assert_eq!(saved.attempt(), Some((1, 3)));

    // Parado e retomado com a aba viva: o mesmo agente continua.
    let ws = w.ws.clone();
    w.cx.update(|_, cx| ws.update(cx, |ws, _| ws.settle_runs()));
    assert_eq!(progress(&mut w), Progress::Paused);
    w.cx.update(|window, cx| ws.update(cx, |ws, cx| ws.resume_run(1, false, window, cx)));
    w.cx.run_until_parked();
    assert_eq!((progress(&mut w), lab.log().len()), (Progress::Running, 1));
    assert_eq!(w.read(|ws, _| ws.runs[&1].run.round(2)), saved.round(2));
}

#[gpui::test]
fn another_branch_waits_for_the_person(cx: &mut TestAppContext) {
    let lab = lab();
    let switch = ["switch", "-q", "-c", "desvio"];
    assert!(Command::new("git").arg("-C").arg(&lab.dir).args(switch).status().unwrap().success());
    let mut w = lab.open(cx);
    w.click("retomar-fluxo");
    w.cx.run_until_parked();
    assert_eq!((progress(&mut w), lab.log().len()), (Progress::Paused, 0));
    w.click("continuar-fluxo");
    lab.wait_log(&mut w, &["agente"]);
}

#[gpui::test]
fn a_missing_folder_offers_no_way_around(cx: &mut TestAppContext) {
    let lab = lab();
    std::fs::remove_dir_all(&lab.dir).unwrap();
    let mut w = lab.open(cx);
    w.click("retomar-fluxo");
    w.cx.run_until_parked();
    assert!(w.cx.debug_bounds("conferir-fluxo").is_some());
    assert!(w.cx.debug_bounds("continuar-fluxo").is_none());
    assert_eq!((progress(&mut w), lab.log().len()), (Progress::Paused, 0));
}

/// Percurso público: o shell fica à frente, a prévia não dispara nada e o agente
/// simulado entrega o aviso pelo mesmo arquivo que um agente real usa.
fn quick_lab<'a>(
    command: &str,
    attempts: &str,
    cx: &'a mut TestAppContext,
) -> (Home, Window<'a>, PathBuf) {
    let home = Home::new();
    let project = home.folder("loja");
    repo(&project);
    home.task(&project, &project, harness::TERMINAL);
    let program = home.folder("bin").join("claude");
    let script = "#!/bin/sh\nmkdir -p .enxame\nn=$(cat .enxame/round 2>/dev/null || echo 0)\nn=$((n+1))\necho $n > .enxame/round\nprintf '{\"outcome\":\"ok\",\"summary\":\"Conferido pelo agente simulado\"}' > .enxame/aviso-2-$n.json\nexec sleep 60\n";
    let done = Command::new("sh")
        .args(["-c", "printf %s \"$1\" > \"$0\" && chmod 755 \"$0\""])
        .arg(&program)
        .arg(script)
        .status()
        .unwrap();
    assert!(done.success());
    std::fs::write(
        home.folder("config").join("harnesses.json"),
        serde_json::json!([{"id":"claude","command":program}]).to_string(),
    )
    .unwrap();
    let mut w = home.open(cx);
    let ws = w.ws.clone();
    w.cx.update(|window, cx| {
        ws.update(cx, |ws, cx| {
            ws.select_task(1, window, cx);
        })
    });
    spin(&mut w, |ws, cx| ws.terminals[&1].tabs[0].view.read(cx).text(0).contains("cwd="));
    w.cx.simulate_input("rascunho");
    spin(&mut w, |ws, cx| ws.terminals[&1].tabs[0].view.read(cx).text(0).contains("rascunho"));
    w.click("novo-ralph");
    spin(
        &mut w,
        |ws, _| matches!(&ws.modal,Some(super::modals::Modal::NewTask(f)) if !f.checking && f.shown_base().is_some()),
    );
    let ws = w.ws.clone();
    w.cx.update(|window, cx| {
        ws.update(cx, |ws, cx| {
            let Some(super::modals::Modal::NewTask(f)) = &mut ws.modal else { panic!() };
            f.prompt.update(cx, |p, cx| p.set_value("Corrigir frete", window, cx));
            f.author_name.update(cx, |p, cx| p.set_value("Teste", window, cx));
            f.author_email.update(cx, |p, cx| p.set_value("teste@example.com", window, cx));
            let r = f.ralph.as_mut().unwrap();
            r.command.update(cx, |p, cx| p.set_value(command, window, cx));
            r.attempts.update(cx, |p, cx| p.set_value(attempts, window, cx));
        })
    });
    (home, w, project)
}

fn spin(w: &mut Window, done: impl Fn(&super::workspace::Workspace, &gpui::App) -> bool) {
    let limit = Instant::now() + Duration::from_secs(20);
    loop {
        w.cx.run_until_parked();
        if w.read(&done) {
            return;
        }
        assert!(
            Instant::now() < limit,
            "condição não ocorreu: {:?}",
            w.read(|ws, _| (
                ws.toast.as_ref().map(|t| t.text.clone()),
                ws.runs.values().map(|l| l.run.clone()).collect::<Vec<_>>(),
                match &ws.modal {
                    Some(super::modals::Modal::NewTask(f)) => f.error.clone(),
                    _ => None,
                }
            ))
        );
        w.cx.executor().advance_clock(Duration::from_millis(100));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn quick_ralph_previews_runs_twice_and_keeps_the_shell_draft(cx: &mut TestAppContext) {
    let (home,mut w,_)=quick_lab("n=$(cat .enxame/tests 2>/dev/null || echo 0); n=$((n+1)); echo $n > .enxame/tests; echo SEG$((40+2)); test $n -eq 2","3",cx);
    w.click("conferir-ralph");
    assert_eq!(home.store().tasks().unwrap().len(), 1, "prévia não inicia agente");
    w.click("conferir-ralph");
    spin(&mut w, |ws, _| ws.runs.values().any(|l| l.run.progress == Progress::Finished));
    let id = w.read(|ws, _| *ws.runs.keys().next().unwrap());
    let run = w.read(|ws, _| ws.runs[&id].run.clone());
    assert_eq!(
        run.tests.iter().map(|t| (t.attempt, t.passed)).collect::<Vec<_>>(),
        [(1, false), (2, true)]
    );
    assert!(!run.record().contains("SEG42"));
    assert_eq!(w.read(|ws, _| ws.active), Some(1));
    assert!(w.read(|ws, cx| ws.terminals[&1].tabs[0].view.read(cx).has_draft()));
    w.click("aba-ralph");
    w.click("registro-ralph");
    assert!(w.read(|ws,_|matches!(&ws.modal,Some(super::modals::Modal::Record(s)) if s.contains("Teste passou")&&!s.contains("SEG42"))));
    w.keys("escape");
    w.click("voltar-shell");
    assert_eq!(w.read(|ws, _| ws.active), Some(1));
    assert!(w.read(|ws, cx| ws.terminals[&1].tabs[0].view.read(cx).has_draft()));
}

#[gpui::test]
fn quick_ralph_limit_one_preserves_work_and_names_the_cause(cx: &mut TestAppContext) {
    let (_home, mut w, _) =
        quick_lab("echo SEG$((40+2)); echo trabalho > .enxame/feito; exit 1", "1", cx);
    w.click("conferir-ralph");
    w.click("conferir-ralph");
    spin(&mut w, |ws, _| ws.runs.values().any(|l| l.run.cause().is_some()));
    let run = w.read(|ws, _| ws.runs.values().next().unwrap().run.clone());
    assert_eq!(run.cause(), Some(crate::flow::engine::Cause::Attempts));
    assert_eq!(run.tests.len(), 1);
    assert!(run.places.values().next().unwrap().dir.join(".enxame/feito").exists());
    assert!(!run.record().contains("SEG42"));
}

#[gpui::test]
fn quick_ralph_rejects_invalid_settings_and_reconfirms_edits(cx: &mut TestAppContext) {
    let (home, mut w, _) = quick_lab("true", "0", cx);
    w.click("conferir-ralph");
    assert!(w.read(
        |ws, _| matches!(&ws.modal,Some(super::modals::Modal::NewTask(f)) if f.error.is_some())
    ));
    let ws = w.ws.clone();
    w.cx.update(|window, cx| {
        ws.update(cx, |ws, cx| {
            if let Some(super::modals::Modal::NewTask(f)) = &mut ws.modal {
                f.ralph.as_ref().unwrap().attempts.update(cx, |i, cx| i.set_value("1", window, cx));
            }
        })
    });
    w.click("conferir-ralph");
    w.cx.update(|window, cx| {
        ws.update(cx, |ws, cx| {
            if let Some(super::modals::Modal::NewTask(f)) = &mut ws.modal {
                f.ralph
                    .as_ref()
                    .unwrap()
                    .command
                    .update(cx, |i, cx| i.set_value("false", window, cx));
            }
        })
    });
    w.click("conferir-ralph");
    assert_eq!(home.store().tasks().unwrap().len(), 1, "alteração exige conferir de novo");
}

#[gpui::test]
fn quick_ralph_keeps_a_test_result_received_while_paused(cx: &mut TestAppContext) {
    let (_home,mut w,_)=quick_lab("echo tentativa >> .enxame/conta; touch .enxame/iniciou; while [ ! -f .enxame/soltar ]; do sleep 0.02; done; echo SEG$((40+2)); true","3",cx);
    w.click("conferir-ralph");
    w.click("conferir-ralph");
    spin(&mut w, |ws, _| {
        ws.runs
            .values()
            .any(|l| l.run.places.values().any(|p| p.dir.join(".enxame/iniciou").exists()))
    });
    let (id, dir) = w.read(|ws, _| {
        let (&id, l) = ws.runs.iter().next().unwrap();
        (id, l.run.places.values().next().unwrap().dir.clone())
    });
    w.click("aba-ralph");
    w.click("pausar-ralph");
    let before = w.read(|ws, _| ws.runs[&id].run.spent_ms);
    std::fs::write(dir.join(".enxame/soltar"), "").unwrap();
    spin(&mut w, |ws, cx| {
        ws.terminals[&id].tabs.iter().any(|t| {
            t.step == Some(3) && matches!(t.view.read(cx).status(), crate::term::Status::Exited(0))
        })
    });
    assert_eq!(w.read(|ws, _| ws.runs[&id].run.progress), Progress::Paused);
    assert!(w.read(|ws, _| ws.runs[&id].run.tests.is_empty()));
    assert_eq!(w.read(|ws, _| ws.runs[&id].run.spent_ms), before);
    w.click("retomar-fluxo");
    spin(&mut w, |ws, _| ws.runs[&id].run.progress == Progress::Finished);
    let run = w.read(|ws, _| ws.runs[&id].run.clone());
    assert_eq!(run.tests.len(), 1);
    assert_eq!(run.attempt(), Some((1, 3)));
    assert_eq!(std::fs::read_to_string(dir.join(".enxame/conta")).unwrap(), "tentativa\n");
    assert!(!run.record().contains("SEG42"));
}
