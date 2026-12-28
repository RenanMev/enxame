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
