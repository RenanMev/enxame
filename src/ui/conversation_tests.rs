//! Conversas entre etapas com um processo e um PTY reais, sem chamadas a modelos.

use std::process::Command;

use gpui::TestAppContext;

use super::*;
use crate::flow::{
    engine::Place,
    model::agent_flows,
    notice::{Notice, Outcome},
};
use crate::ui::shell_tests::{repo, Home};

#[gpui::test]
fn conversation_choices_reuse_a_process_and_keep_independent_reviews_separate(
    cx: &mut TestAppContext,
) {
    let home = Home::new();
    let project = home.folder("loja");
    repo(&project);
    home.task(&project, &project, harness::FLOW);
    let program = home.folder("bin").join("agente");
    assert!(Command::new("sh")
        .args(["-c", "printf %s \"$1\" > \"$0\" && chmod 755 \"$0\""])
        .arg(&program)
        .arg("#!/bin/sh\nexec sleep 60\n")
        .status()
        .unwrap()
        .success());
    std::fs::write(
        home.folder("config").join("harnesses.json"),
        serde_json::json!([{"id":"claude", "command":program}]).to_string(),
    )
    .unwrap();
    let mut flow = agent_flows().remove(1);
    flow.step_mut(3).unwrap().conversation_from = Some(2);
    flow.step_mut(4).unwrap().conversation_from = Some(3);
    let place = Place {
        dir: project.clone(),
        branch: "main".into(),
        base: git::head_commit(&project).unwrap(),
    };
    let mut w = home.open(cx);
    let ws = w.ws.clone();
    w.cx.update(|window, cx| {
        ws.update(cx, |ws, cx| {
            ws.begin_run(1, Run::new(flow, "Corrigir frete".into(), place), window, cx);
        })
    });
    let original = w.read(|ws, cx| ws.step_tab(1, 2).unwrap().1.view.read(cx).process().unwrap());
    let finish = |step, outcome| Event::Notice {
        step,
        round: 1,
        notice: Notice { outcome, summary: "Prova da etapa anterior".into() },
        problem: None,
    };
    w.cx.update(|window, cx| {
        ws.update(cx, |ws, cx| {
            ws.tell(1, finish(2, Outcome::Ok), window, cx);
            assert_eq!(ws.terminals[&1].tabs.len(), 1);
            let tab = ws.step_tab(1, 3).unwrap().1;
            assert_eq!(tab.step, Some(3));
            assert_eq!(tab.view.read(cx).process().unwrap(), original);
            let text = &ws.runs[&1].outbox[&3].text;
            assert!(text.contains("Corrija a causa"), "a próxima etapa recebe suas instruções");
            assert!(text.contains("Corrigir frete"));
            assert!(text.contains("Prova da etapa anterior"));
            assert!(text.contains("avisar-3"));
            // Confirma o envio para exercer a transição seguinte pelo motor.
            ws.confirm_sent(1, 3, 1, window, cx);
            ws.tell(1, finish(3, Outcome::Ok), window, cx);
            assert_eq!(ws.terminals[&1].tabs.len(), 1);
            assert_eq!(ws.step_tab(1, 4).unwrap().1.view.read(cx).process().unwrap(), original);
            ws.confirm_sent(1, 4, 1, window, cx);
            ws.tell(1, finish(4, Outcome::Ok), window, cx);
            assert_eq!(ws.terminals[&1].tabs.len(), 2, "revisor tem conversa independente");
            assert_ne!(ws.step_tab(1, 5).unwrap().1.view.read(cx).process().unwrap(), original);
            ws.tell(1, finish(5, Outcome::No), window, cx);
            assert_eq!(ws.terminals[&1].tabs.len(), 2, "devolução retoma a conversa de execução");
            assert_eq!(ws.step_tab(1, 3).unwrap().1.view.read(cx).process().unwrap(), original);
            assert_eq!(ws.step_tab(1, 3).unwrap().1.step, Some(3));
            assert!(ws.runs[&1].outbox[&3].text.contains("Corrija a causa"));
            // Sem a aba anterior (como ao reabrir o app), recomeça com o briefing completo.
            ws.terminals.get_mut(&1).unwrap().tabs.clear();
            ws.ask_agent(
                1,
                3,
                2,
                "Tarefa e resumo recuperados".into(),
                "só continuação".into(),
                false,
                false,
                window,
                cx,
            )
            .unwrap();
            assert_eq!(ws.terminals[&1].tabs.len(), 1);
            assert_ne!(ws.step_tab(1, 3).unwrap().1.view.read(cx).process().unwrap(), original);
            assert!(ws.toast.as_ref().unwrap().text.contains("conversa nova"));
        })
    });
}
