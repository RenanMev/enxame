//! Abrir um shell e digitar nele, na janela de verdade e com um PTY de verdade.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::{Duration, Instant},
};

use gpui::{prelude::*, Entity, TestAppContext, VisualTestContext};
use gpui_component::Root;

use super::{
    modals::Modal,
    workspace::{Paths, Workspace},
};
use crate::{
    flow::{
        engine::Run,
        model::examples,
        work::{self, Site},
    },
    git, harness,
    store::{Store, Task},
};

/// `SHELL` vale para o processo inteiro, então muda uma vez só, para todos os testes.
fn use_fake_shell() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        std::env::set_var("SHELL", concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui/shell-falso.sh"));
    });
}

pub struct Home {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
}

impl Home {
    pub fn new() -> Self {
        use_fake_shell();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        Self { _dir: dir, root }
    }

    pub fn folder(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    pub fn store(&self) -> Store {
        Store::open(&self.root.join("dados/enxame.db")).unwrap()
    }

    fn project(&self, path: &Path) {
        self.store().add_project("loja", path).unwrap();
    }

    /// Um projeto e um terminal nele, na pasta pedida.
    fn terminal(&self, project: &Path, dir: &Path) {
        self.task(project, dir, harness::TERMINAL);
    }

    fn task(&self, project: &Path, dir: &Path, harness: &str) {
        let store = self.store();
        let project_id = store.add_project("loja", project).unwrap().id;
        let mut task = Task {
            id: 0,
            project_id,
            title: "Terminal".into(),
            harness: harness.into(),
            model: None,
            dir: dir.into(),
            branch: None,
            base_commit: None,
        };
        store.add_task(&mut task).unwrap();
    }

    pub fn open<'a>(&self, cx: &'a mut TestAppContext) -> Window<'a> {
        // O PTY responde por threads que o relógio do teste não conhece.
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            super::theme::init(cx);
            cx.set_reduce_motion(true);
            super::bind_keys(cx);
        });
        let paths = Paths { data: self.root.join("dados"), config: self.root.join("config") };
        let mut found = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let ws = cx.new(|cx| Workspace::new(paths, window, cx).unwrap());
            found = Some(ws.clone());
            Root::new(ws, window, cx)
        });
        Window { ws: found.unwrap(), cx }
    }
}

pub struct Window<'a> {
    pub ws: Entity<Workspace>,
    pub cx: &'a mut VisualTestContext,
}

impl Window<'_> {
    pub fn read<R>(&mut self, f: impl FnOnce(&Workspace, &gpui::App) -> R) -> R {
        self.cx.update(|_, cx| f(self.ws.read(cx), cx))
    }

    pub fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
    }

    pub fn click(&mut self, button: &'static str) {
        let place = self.cx.debug_bounds(button).unwrap_or_else(|| panic!("falta {button}"));
        self.cx.simulate_click(place.center(), Default::default());
    }

    /// O que está escrito na aba à frente.
    fn screen(&mut self) -> String {
        self.read(|ws, cx| ws.active_tab().map(|t| t.view.read(cx).text(0)).unwrap_or_default())
    }

    fn cursor(&mut self) -> (i32, usize) {
        self.read(|ws, cx| {
            let term = ws.active_tab().unwrap().view.read(cx).term();
            let at = term.lock().grid().cursor.point;
            (at.line.0, at.column.0)
        })
    }

    #[track_caller]
    fn wait(&mut self, text: &str) {
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            self.cx.run_until_parked();
            let screen = self.screen();
            if screen.contains(text) {
                return;
            }
            assert!(Instant::now() < limit, "“{text}” não apareceu em:\n{}", screen.trim_end());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn tabs(&mut self) -> usize {
        self.read(|ws, _| {
            ws.active.and_then(|id| ws.terminals.get(&id)).map_or(0, |s| s.tabs.len())
        })
    }

    /// Terminais, fluxos andando e fluxos gravados.
    fn made(&mut self) -> (usize, usize, usize) {
        self.read(|ws, _| {
            (ws.store.tasks().unwrap().len(), ws.runs.len(), ws.store.runs().unwrap().len())
        })
    }
}

pub fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

pub fn repo(path: &Path) {
    run_git(path, &["init", "-q", "-b", "main"]);
    let author = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    let commit = ["-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "c"];
    run_git(path, &[&author[..], &commit[..]].concat());
}

#[gpui::test]
fn a_new_tab_opens_in_the_worktree(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("loja");
    repo(&project);
    let tree =
        git::create_worktree_at(&project, "frete", git::head_commit(&project).unwrap()).unwrap();
    home.terminal(&project, &tree.path);
    let worktrees = run_git(&project, &["worktree", "list"]);

    let mut w = home.open(cx);
    let before = w.made();
    w.keys("ctrl-shift-t x");
    w.wait(&format!("cwd={}", tree.path.display()));
    w.wait("x\n");

    assert_eq!(w.tabs(), 1);
    assert_eq!(w.made(), before);
    assert!(w.read(|ws, _| ws.modal.is_none()));
    assert_eq!(run_git(&project, &["worktree", "list"]), worktrees);
}

#[gpui::test]
fn unsent_text_survives_changing_tabs(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("loja");
    home.terminal(&project, &project);

    let mut w = home.open(cx);
    w.keys("ctrl-shift-t");
    w.wait("cwd=");
    w.cx.simulate_input("rascunho");
    w.wait("rascunho");
    let (screen, cursor) = (w.screen(), w.cursor());
    assert_eq!(cursor.1, "rascunho".len());

    w.keys("ctrl-shift-t");
    w.wait("cwd=");
    w.cx.simulate_input("outra");
    w.wait("outra");
    assert_eq!(w.tabs(), 2);
    assert!(!w.screen().contains("rascunho"));

    w.keys("ctrl-shift-tab");
    assert_eq!((w.screen(), w.cursor()), (screen, cursor));
    // O teclado voltou junto, no mesmo ponto do texto.
    w.cx.simulate_input("!");
    w.wait("rascunho!");
    w.keys("ctrl-tab");
    assert!(w.screen().contains("outra") && !w.screen().contains('!'));
}

#[gpui::test]
fn escape_in_a_dialog_stays_there(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("loja");
    home.terminal(&project, &project);

    let mut w = home.open(cx);
    w.keys("ctrl-shift-t");
    w.wait("cwd=");
    // Paleta, novo terminal, abrir projeto, renomear e buscar.
    let dialogs = ["p", "n", "o", "r", "k"];
    let mut typed = String::new();
    for key in dialogs {
        w.keys(&format!("ctrl-shift-{key}"));
        // Digitado no diálogo, não pode aparecer no terminal.
        w.cx.simulate_input("w");
        w.keys("escape");
        assert!(w.read(|ws, _| ws.modal.is_none() && ws.renaming.is_none()), "{key} não fechou");
        w.cx.simulate_input(key);
        typed.push_str(key);
        w.wait(&typed);
        assert!(!w.screen().contains("^["), "Escape de {key} chegou ao shell:\n{}", w.screen());
    }
    // Sem diálogo, Escape é do programa: é assim que ele apareceria acima.
    w.keys("escape");
    w.wait(&format!("{typed}^["));
}

#[gpui::test]
fn one_click_opens_a_shell_in_the_project(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("sem git");
    home.project(&project);

    let mut w = home.open(cx);
    assert_eq!(w.made(), (0, 0, 0));
    w.click("shell-em-1");
    // Sem esperar nada: a primeira tecla é do shell.
    w.cx.simulate_input("a");
    w.wait(&format!("cwd={}", project.display()));
    w.wait("a\n");
    assert_eq!((w.tabs(), w.made()), (1, (1, 0, 0)));
    let task = w.read(|ws, _| {
        assert!(ws.modal.is_none());
        ws.active_task().cloned().unwrap()
    });
    assert_eq!((task.harness.as_str(), task.dir), (harness::TERMINAL, project));
    assert_eq!((task.branch, task.base_commit), (None, None));

    // Outro clique abre outro shell: o primeiro pode estar ocupado.
    w.click("shell-em-1");
    w.cx.simulate_input("b");
    w.wait("b\n");
    assert!(!w.screen().contains("ab"));
    assert_eq!(w.made(), (2, 0, 0));
}

#[gpui::test]
fn an_empty_project_offers_the_shell(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("loja");
    repo(&project);
    home.project(&project);

    let mut w = home.open(cx);
    w.click("primeiro-shell-1");
    w.cx.simulate_input("a");
    w.wait(&format!("cwd={}", project.display()));
    w.wait("a\n");
    assert_eq!(w.made(), (1, 0, 0));
    assert_eq!(run_git(&project, &["worktree", "list"]).lines().count(), 1);
}

#[gpui::test]
fn a_missing_folder_only_warns(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("loja");
    home.project(&project);
    std::fs::remove_dir(&project).unwrap();

    let mut w = home.open(cx);
    w.click("shell-em-1");
    assert_eq!((w.tabs(), w.made()), (0, (0, 0, 0)));
    let said = w.read(|ws, _| ws.toast.clone().unwrap());
    assert!(said.error && said.text.contains("não existe mais"), "{}", said.text);
}

#[gpui::test]
fn the_shortcut_works_with_nothing_open(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("loja");
    home.project(&project);

    let mut w = home.open(cx);
    w.keys("ctrl-shift-t a");
    w.wait(&format!("cwd={}", project.display()));
    w.wait("a\n");
    assert_eq!((w.tabs(), w.made()), (1, (1, 0, 0)));
    // Com um terminal à frente, o mesmo atalho só acrescenta uma aba.
    w.keys("ctrl-shift-t");
    assert_eq!((w.tabs(), w.made()), (2, (1, 0, 0)));
}

#[gpui::test]
fn without_projects_the_shortcut_asks_for_one(cx: &mut TestAppContext) {
    let home = Home::new();
    let mut w = home.open(cx);
    w.keys("ctrl-shift-t");
    assert!(w.read(|ws, _| matches!(ws.modal, Some(Modal::AddProject(_)))));
    assert_eq!(w.made(), (0, 0, 0));
}

#[gpui::test]
fn enter_on_the_first_screen_opens_the_shell(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("loja");
    home.project(&project);

    let mut w = home.open(cx);
    assert!(w.cx.debug_bounds("abrir-shell").is_some());
    w.keys("enter a");
    w.wait(&format!("cwd={}", project.display()));
    w.wait("a\n");
    assert_eq!(w.made(), (1, 0, 0));
}

#[gpui::test]
fn a_direct_shell_keeps_the_suggested_agent(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("loja");
    home.task(&project, &project, "codex");

    let mut w = home.open(cx);
    // Vale também numa máquina sem o Codex.
    w.cx.update(|_, cx| w.ws.update(cx, |ws, _| ws.installed = None));
    w.click("shell-em-1");
    w.keys("ctrl-shift-n");
    let suggested = w.read(|ws, _| match &ws.modal {
        Some(Modal::NewTask(form)) => form.harness.clone(),
        _ => panic!("o formulário não abriu"),
    });
    assert_eq!(suggested, "codex");
    assert_eq!(w.made(), (2, 0, 0));
}

#[gpui::test]
fn a_setup_is_reviewed_before_a_flow_and_refusing_keeps_the_shell(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("loja");
    repo(&project);
    let store = home.store();
    let id = store.add_project("loja", &project).unwrap().id;
    let log = home.root.join("rodou");
    store.set_setup(id, &format!("echo um >> '{}'", log.display())).unwrap();

    let mut w = home.open(cx);
    w.keys("ctrl-shift-n");
    w.cx.update(|window, cx| {
        w.ws.update(cx, |ws, cx| {
            let flow = ws.flows[0].id;
            ws.choose_flow(flow, window, cx);
            let Some(Modal::NewTask(form)) = &ws.modal else { panic!("o formulário não abriu") };
            form.prompt.clone().update(cx, |p, cx| p.set_value("frete", window, cx));
        })
    });
    let limit = Instant::now() + Duration::from_secs(20);
    while w.read(|ws, _| {
        !matches!(&ws.modal, Some(Modal::NewTask(f))
            if !f.checking && f.origin.is_some() && f.shown_base().is_some())
    }) {
        assert!(Instant::now() < limit, "o formulário não conferiu o projeto");
        w.cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    let asks = |w: &mut Window| {
        w.cx.run_until_parked();
        w.read(|ws, cx| match &ws.modal {
            Some(Modal::NewTask(form)) => ws.setup_unapproved(form, cx),
            _ => panic!("o formulário fechou"),
        })
    };

    assert!(asks(&mut w));
    w.keys("ctrl-enter");
    w.cx.run_until_parked();
    let said = w.read(|ws, _| match &ws.modal {
        Some(Modal::NewTask(form)) => form.error.clone().unwrap(),
        _ => panic!("o formulário fechou"),
    });
    assert!(said.contains("aprove o preparo"), "{said}");
    assert_eq!(w.made(), (0, 0, 0));

    w.click("aprovar-preparo");
    assert!(!asks(&mut w));
    let approved = w.read(|ws, _| ws.site(id).unwrap().approved);
    assert!(approved.is_some());
    // Editar o campo pede outra revisão; a aprovação gravada continua a do texto antigo.
    w.cx.update(|window, cx| {
        w.ws.update(cx, |ws, cx| {
            let Some(Modal::NewTask(form)) = &ws.modal else { panic!() };
            form.setup.clone().update(cx, |s, cx| s.set_value("echo dois", window, cx));
        })
    });
    assert!(asks(&mut w));
    assert!(w.cx.debug_bounds("aprovar-preparo").is_some());

    // Recusar é fechar: nada foi criado nem rodou, e o shell abre.
    w.keys("escape");
    assert!(w.read(|ws, _| ws.modal.is_none()), "o Escape não fechou");
    w.keys("ctrl-shift-t a");
    w.wait("a\n");
    assert_eq!(w.made(), (1, 0, 0));
    assert!(!log.exists());
    assert_eq!(run_git(&project, &["worktree", "list"]).lines().count(), 1);
}

#[gpui::test]
fn a_terminal_in_a_flow_copy_receives_its_port(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("loja");
    repo(&project);
    let projects = vec![];
    let site = Site { repo: project.clone(), setup: String::new(), approved: None, projects };
    let place = site.root_from("frete", &project).unwrap();
    let port = work::port_of(&place.dir).unwrap();
    home.terminal(&project, &place.dir);

    let mut w = home.open(cx);
    w.keys("ctrl-shift-t");
    w.wait(&format!("cwd={}", place.dir.display()));
    w.wait(&format!("porta={port}"));
}

#[gpui::test]
fn the_header_tells_the_port_of_a_flow_task_and_offers_another(cx: &mut TestAppContext) {
    let home = Home::new();
    let project = home.folder("loja");
    repo(&project);
    let projects = vec![];
    let site = Site { repo: project.clone(), setup: String::new(), approved: None, projects };
    let place = site.root_from("frete", &project).unwrap();
    home.task(&project, &place.dir, harness::FLOW);
    let store = home.store();
    let task = store.tasks().unwrap()[0].id;
    let mut run = Run::new(examples().remove(0), "frete".into(), place.clone());
    run.start();
    store.save_run(task, &run).unwrap();
    let first = work::port_of(&place.dir).unwrap();

    let mut w = home.open(cx);
    w.cx.update(|window, _| window.activate_window());
    let shows = |w: &mut Window, chip: &'static str| {
        let limit = Instant::now() + Duration::from_secs(20);
        while w.cx.debug_bounds(chip).is_none() {
            assert!(Instant::now() < limit, "falta {chip}");
            w.cx.executor().advance_clock(Duration::from_secs(2));
            w.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    shows(&mut w, "porta-livre");
    // Um teste em paralelo pode estar de passagem pela mesma porta.
    let other = loop {
        if let Ok(found) = std::net::TcpListener::bind(("127.0.0.1", first)) {
            break found;
        }
    };
    shows(&mut w, "porta-ocupada");
    w.click("porta-ocupada");
    assert_ne!(work::port_of(&place.dir).unwrap(), first);
    shows(&mut w, "porta-livre");
    drop(other);
}
