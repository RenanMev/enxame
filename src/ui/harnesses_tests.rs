//! A tela de agentes, com um programa falso no lugar do Claude. Nenhum agente de verdade roda.

use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

use gpui::TestAppContext;

use super::{
    shell_tests::{Home, Window},
    workspace::Page,
};
use crate::harness::{self, version::Version, Harness};

/// Um `claude` que anota cada execução e responde depois de `delay` segundos.
fn fake(home: &Home, folder: &str, version: &str, delay: &str) -> PathBuf {
    let file = home.folder(folder).join("claude");
    let log = home.root.join("registro");
    let script = format!(
        "#!/bin/sh\necho \"$0 $*\" >> '{}'\nsleep {delay}\necho '{version} (falso)'\n",
        log.display()
    );
    // Escrito por outro processo, para nenhum `fork` paralelo herdar o arquivo aberto.
    let write = "printf %s \"$1\" > \"$0\" && chmod 755 \"$0\"";
    let done = Command::new("sh").args(["-c", write]).arg(&file).arg(script).status();
    assert!(done.unwrap().success());
    file
}

fn runs(home: &Home) -> Vec<String> {
    let log = std::fs::read_to_string(home.root.join("registro")).unwrap_or_default();
    log.lines().map(Into::into).collect()
}

/// O app aberto na tela de agentes, com o Claude trocado pelo programa falso.
fn open<'a>(home: &Home, program: &std::path::Path, cx: &'a mut TestAppContext) -> Window<'a> {
    let file = home.folder("config").join("harnesses.json");
    let saved = serde_json::json!([{ "id": "claude", "command": program }]);
    std::fs::write(file, saved.to_string()).unwrap();
    let mut w = home.open(cx);
    w.keys("ctrl-shift-h");
    w.cx.run_until_parked();
    assert!(w.read(|ws, _| ws.page == Page::Harnesses));
    w
}

fn claude(w: &mut Window) -> Harness {
    w.read(|ws, _| ws.harness("claude"))
}

/// `None` sem pedido; `Some(None)` enquanto lê.
fn answer(w: &mut Window) -> Option<Option<Version>> {
    w.read(|ws, _| ws.versions.get("claude").map(|c| c.answer.clone()))
}

/// Pede a versão sem deixar o programa responder ainda.
fn ask(w: &mut Window) {
    let ws = w.ws.clone();
    w.cx.update(|_, cx| ws.update(cx, |ws, cx| ws.check_version("claude", cx)));
}

/// Digita num campo da linha do Claude, sem dar tempo às tarefas de fundo.
fn write(w: &mut Window, command: bool, text: &str) {
    let ws = w.ws.clone();
    w.cx.update(|window, cx| {
        let form = ws.read(cx).forms.iter().find(|f| f.id == "claude").unwrap();
        let field = if command { form.command.clone() } else { form.args.clone() };
        field.update(cx, |field, cx| {
            field.set_value("", window, cx);
            field.insert(text.to_string(), window, cx);
        });
    });
}

#[gpui::test]
fn only_a_click_runs_the_agent(cx: &mut TestAppContext) {
    let home = Home::new();
    let program = fake(&home, "bin", "1.2.3", "0");
    let mut w = open(&home, &program, cx);
    assert_eq!(answer(&mut w), None);
    assert_eq!(runs(&home), [""; 0], "abrir a tela executou o agente");

    w.click("versao-claude");
    w.cx.run_until_parked();
    assert_eq!(answer(&mut w), Some(Some(Version::Found("1.2.3 (falso)".into()))));
    assert_eq!(runs(&home), [format!("{} --version", program.display())]);
}

#[gpui::test]
fn a_slow_agent_does_not_hold_the_screen(cx: &mut TestAppContext) {
    let home = Home::new();
    let program = fake(&home, "bin", "1.2.3", "1");
    let mut w = open(&home, &program, cx);

    let started = Instant::now();
    ask(&mut w);
    // Um segundo pedido enquanto o primeiro não volta não abre outro processo.
    ask(&mut w);
    write(&mut w, false, "--verbose \"a b\"");
    assert!(started.elapsed() < Duration::from_millis(900), "a interface esperou o programa");
    assert_eq!(answer(&mut w), Some(None));
    assert_eq!(claude(&mut w).args, ["--verbose", "a b"]);

    w.cx.run_until_parked();
    assert_eq!(answer(&mut w), Some(Some(Version::Found("1.2.3 (falso)".into()))));
    assert_eq!(runs(&home).len(), 1);

    // O que foi digitado está gravado, com a proteção da assinatura intacta.
    let saved = harness::load(&home.root.join("config/harnesses.json")).unwrap();
    assert_eq!(saved[0], claude(&mut w));
    assert!(saved[0].subscription_only);
    assert!(saved[0].unset_env().contains(&"ANTHROPIC_API_KEY".into()));
}

#[gpui::test]
fn another_command_discards_the_answer(cx: &mut TestAppContext) {
    let home = Home::new();
    let program = fake(&home, "bin", "1.2.3", "0");
    let other = fake(&home, "outra", "4.5.6", "0");
    let mut w = open(&home, &program, cx);

    ask(&mut w);
    write(&mut w, true, &other.to_string_lossy());
    w.cx.run_until_parked();
    assert_eq!(answer(&mut w), None);
    assert_eq!(w.read(|ws, _| ws.installed.as_ref().unwrap()["claude"].clone()), other);

    w.click("versao-claude");
    w.cx.run_until_parked();
    assert_eq!(answer(&mut w), Some(Some(Version::Found("4.5.6 (falso)".into()))));

    // Um comando que não é o de fábrica nem mostra o botão, e pedir não o executa.
    let before = runs(&home).len();
    write(&mut w, true, "/bin/sh");
    w.cx.run_until_parked();
    assert!(w.cx.debug_bounds("versao-claude").is_none());
    ask(&mut w);
    w.cx.run_until_parked();
    assert_eq!((answer(&mut w), runs(&home).len()), (None, before));
}

#[gpui::test]
fn a_missing_agent_offers_no_check(cx: &mut TestAppContext) {
    let home = Home::new();
    let mut w = open(&home, &home.root.join("nada/claude"), cx);
    assert!(w.read(|ws, _| !ws.installed.as_ref().unwrap().contains_key("claude")));
    assert!(w.cx.debug_bounds("versao-claude").is_none());
}
