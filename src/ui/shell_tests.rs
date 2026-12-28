//! Abrir um shell e digitar nele, na janela de verdade e com um PTY de verdade.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::{Duration, Instant},
};

use gpui::{
    prelude::*, Entity, SystemNotification, SystemNotificationResponse, TestAppContext,
    VisualTestContext,
};
use gpui_component::Root;

use super::{
    modals::Modal,
    workspace::{Paths, Workspace},
};
use crate::{
    flow::{
        engine::{Place, Run},
        model::{examples, Exit, Flow, Kind, Step},
        work::{self, Site},
    },
    git,
    harness::{self, Start},
    store::{Store, Task},
    term::{Status, TerminalView},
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

    pub fn task(&self, project: &Path, dir: &Path, harness: &str) {
        let store = self.store();
        let known = store.projects().unwrap().into_iter().find(|p| p.path == project);
        let project_id = known.unwrap_or_else(|| store.add_project("loja", project).unwrap()).id;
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

    /// Um agente que mostra o que o teste escrever em `fala`. Com `trabalho` na pasta, ele
    /// antes escreve por mais de um segundo, como quem trabalha.
    fn fake_agent(&self) {
        use std::os::unix::fs::PermissionsExt as _;
        let script = self.root.join("agente.sh");
        let text =
            "#!/bin/sh\nif [ -f trabalho ]; then\n  for i in 1 2 3 4 5 6 7 8 9 10 11 12 13; \
                    do echo $i; sleep 0.1; done\nfi\ntouch fala\nexec tail -n +1 -f fala\n";
        std::fs::write(&script, text).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = self.folder("config").join("harnesses.json");
        let agent = serde_json::json!([{ "id": FAKE, "name": "Falso", "command": script }]);
        std::fs::write(config, agent.to_string()).unwrap();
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

const FAKE: &str = "falso";
const MENU: &str = "Posso apagar a pasta?\n❯ 1. Sim\n  2. Não\n";

/// Troca o que o agente falso mostra na tela.
fn show(dir: &Path, screen: &str) {
    use std::io::Write as _;
    let mut file =
        std::fs::OpenOptions::new().create(true).append(true).open(dir.join("fala")).unwrap();
    write!(file, "\x1b[2J\x1b[H{screen}").unwrap();
}

pub struct Window<'a> {
    pub ws: Entity<Workspace>,
    pub cx: &'a mut VisualTestContext,
}

impl Window<'_> {
    pub fn read<R>(&mut self, f: impl FnOnce(&Workspace, &gpui::App) -> R) -> R {
        self.cx.update(|_, cx| f(self.ws.read(cx), cx))
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Workspace, &mut gpui::Window, &mut gpui::Context<Workspace>) -> R,
    ) -> R {
        let ws = self.ws.clone();
        self.cx.update(|window, cx| ws.update(cx, |ws, cx| f(ws, window, cx)))
    }

    /// Espera pelos programas e pelo relógio do app, que no teste só anda aqui.
    #[track_caller]
    fn until(&mut self, what: &str, done: impl Fn(&Workspace, &gpui::App) -> bool) {
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            self.cx.run_until_parked();
            if self.read(&done) {
                return;
            }
            assert!(Instant::now() < limit, "não aconteceu: {what}");
            self.cx.executor().advance_clock(Duration::from_millis(100));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn start(&mut self, task: i64) {
        self.update(|ws, window, cx| {
            ws.start_agent(task, Start::New { prompt: "", model: None }, window, cx)
        });
    }

    /// Um fluxo de uma etapa só, que roda este comando.
    fn start_flow(&mut self, task: i64, dir: &Path, command: &str) {
        let first =
            Step { links: [(Exit::Next, vec![2])].into(), ..Step::new(1, Kind::Start, 0., 0.) };
        let step = Step { text: command.into(), ..Step::new(2, Kind::Command, 0., 0.) };
        let flow = Flow { steps: vec![first, step], ..Default::default() };
        let place = Place { dir: dir.into(), branch: "main".into(), base: String::new() };
        self.update(|ws, window, cx| {
            ws.begin_run(task, Run::new(flow, "apagar".into(), place), window, cx)
        });
    }

    /// Deixa a janela longe, com o sistema aceitando avisos.
    fn leave(&mut self) {
        self.cx.update(|_, cx| cx.set_app_identity("enxame", "Enxame"));
        self.cx.deactivate_window();
    }

    fn told(&mut self) -> Vec<SystemNotification> {
        self.cx.shown_system_notifications()
    }

    /// Clica na notificação mais nova.
    fn follow(&mut self) {
        let tag = self.told().last().unwrap().tag.clone();
        let response = SystemNotificationResponse { tag, action_id: None };
        self.cx.simulate_system_notification_response(response);
        // O clique espera a próxima volta do app.
        self.cx.update(|_, _| {});
        self.cx.run_until_parked();
    }

    /// A tarefa e a aba à frente.
    fn front(&mut self) -> (i64, Option<String>) {
        self.read(|ws, _| (ws.active.unwrap(), ws.active_tab().map(|t| t.label.to_string())))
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

/// O terminal de uma aba, pela posição.
fn view<'a>(ws: &'a Workspace, cx: &'a gpui::App, task: i64, tab: usize) -> &'a TerminalView {
    ws.terminals[&task].tabs[tab].view.read(cx)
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

/// Quem espera, em quatro terminais: um à frente com a tela dividida, dois que terminaram e
/// um fluxo, num projeto recolhido, com a pergunta numa aba que não é a última vista.
#[gpui::test]
fn the_jump_answers_questions_first(cx: &mut TestAppContext) {
    let home = Home::new();
    home.fake_agent();
    let (shop, other) = (home.folder("loja"), home.folder("outra"));
    let (first, second) = (home.folder("loja/um"), home.folder("loja/dois"));
    for dir in [&first, &second] {
        std::fs::write(dir.join("trabalho"), "").unwrap();
    }
    std::fs::write(other.join("fala"), MENU).unwrap();
    home.terminal(&shop, &shop);
    home.task(&shop, &first, FAKE);
    home.task(&shop, &second, FAKE);
    home.task(&other, &other, harness::FLOW);

    let mut w = home.open(cx);
    w.update(|ws, window, cx| ws.select_task(1, window, cx));
    w.wait("cwd=");
    // Dois painéis, com um shell em cada.
    w.keys("ctrl-shift-x ctrl-shift-t");
    w.wait("cwd=");
    w.start(2);
    w.start(3);
    w.until("os dois terminarem", |ws, cx| {
        [2, 3].iter().all(|t| ws.status(*t, cx) == Some(Status::Done))
    });
    // A pergunta chega por último e, mesmo assim, vem antes.
    w.start_flow(4, &other, "tail -n +1 -f fala");
    w.update(|ws, window, cx| {
        ws.select_task(4, window, cx);
        ws.open_shell(window, cx);
        ws.select_task(1, window, cx);
        let project = ws.task(4).unwrap().project_id;
        ws.toggle_project(project, cx);
    });
    w.until("a etapa perguntar", |ws, cx| view(ws, cx, 4, 0).status() == Status::NeedsReply);
    assert_eq!(w.read(|ws, cx| (ws.collapsed.len(), ws.waiting(cx))), (1, 3));

    // Com uma janela aberta, o atalho não faz nada.
    let before = w.front();
    w.keys("ctrl-shift-p ctrl-shift-j");
    assert!(w.read(|ws, _| ws.modal.is_some()));
    assert_eq!(w.front(), before);
    w.keys("escape");

    let question = |w: &mut Window| {
        w.read(|ws, cx| {
            let v = view(ws, cx, 4, 0);
            (v.status(), v.event(), v.text(0).trim().to_string())
        })
    };
    let asked = question(&mut w);
    let step = Some(w.read(|ws, _| ws.terminals[&4].tabs[0].label.to_string()));
    w.keys("ctrl-shift-j");
    assert_eq!(w.front(), (4, step.clone()));
    assert!(w.read(|ws, _| ws.collapsed.is_empty()));
    assert_eq!(question(&mut w), asked, "ver não responde");
    assert_eq!(w.read(|ws, cx| ws.waiting(cx)), 2);

    // Entre os dois, o que espera há mais tempo.
    let mut ended = [2, 3];
    w.read(|ws, cx| ended.sort_by_key(|t| view(ws, cx, *t, 0).event().unwrap().since));
    let mut seen = vec![];
    for _ in 0..3 {
        w.keys("ctrl-shift-j");
        seen.push(w.front().0);
    }
    assert_eq!(seen, [ended[0], ended[1], 4], "sem laço na primeira, e a pergunta continua lá");
    assert_eq!(question(&mut w), asked);
}

#[gpui::test]
fn a_failure_waits_until_the_person_looks(cx: &mut TestAppContext) {
    let home = Home::new();
    home.fake_agent();
    let shop = home.folder("loja");
    home.terminal(&shop, &shop);
    home.task(&shop, &shop, harness::FLOW);

    let mut w = home.open(cx);
    w.update(|ws, window, cx| ws.select_task(1, window, cx));
    w.wait("cwd=");
    w.keys("ctrl-shift-j");
    assert!(w.read(|ws, _| ws.toast.clone().unwrap().text.contains("Nenhum terminal")));
    w.start_flow(2, &shop, "exit 3");
    w.until("o fluxo chamar", |ws, cx| ws.waiting(cx) == 1);
    // Sem pergunta num terminal, a decisão se toma no quadro.
    w.keys("ctrl-shift-j");
    assert_eq!(w.front(), (2, None));
    assert!(w.read(|ws, cx| ws.runs[&2].selected == Some(2) && ws.waiting(cx) == 0));
    // Não há outro: o salto fica onde está.
    w.keys("ctrl-shift-j");
    assert_eq!(w.front(), (2, None));
    // Desistir do fluxo tira ele da lista de quem espera.
    w.update(|ws, _, _| ws.runs.get_mut(&2).unwrap().run.cancel());
    assert!(w.read(|ws, cx| ws.waiting_items(cx).iter().all(|i| i.place.task() != 2)));
}

#[gpui::test]
fn a_deferred_question_stays_in_the_list(cx: &mut TestAppContext) {
    let home = Home::new();
    home.fake_agent();
    let (shop, asks) = (home.folder("loja"), home.folder("loja/um"));
    home.terminal(&shop, &shop);
    home.task(&shop, &asks, FAKE);
    show(&asks, MENU);

    let mut w = home.open(cx);
    w.update(|ws, window, cx| ws.select_task(1, window, cx));
    w.start(2);
    w.until("o agente perguntar", |ws, cx| ws.waiting(cx) == 1);
    w.click("adiar-2");
    assert_eq!(w.read(|ws, cx| ws.waiting(cx)), 0);
    w.keys("ctrl-shift-j");
    assert_eq!(w.front().0, 1);
    assert!(w.read(|ws, _| ws.toast.clone().unwrap().text.contains("adiou")));

    // Continua aberta, e a lista leva até ela.
    assert_eq!(w.read(|ws, cx| ws.status(2, cx)), Some(Status::NeedsReply));
    assert!(w.cx.debug_bounds("adiar-2").is_none());
    w.click("abrir-2");
    assert_eq!(w.front().0, 2);
    w.update(|ws, window, cx| ws.select_task(1, window, cx));

    // Outra pergunta na mesma aba volta ao salto.
    show(&asks, &MENU.replace("a pasta", "o banco"));
    w.until("a outra pergunta contar", |ws, cx| ws.waiting(cx) == 1);
    assert!(w.cx.debug_bounds("adiar-2").is_some());
    w.keys("ctrl-shift-j");
    assert_eq!(w.front().0, 2);
}

#[gpui::test]
fn each_request_notifies_once_and_opens_its_tab(cx: &mut TestAppContext) {
    let home = Home::new();
    home.fake_agent();
    let (shop, asks) = (home.folder("loja"), home.folder("loja/um"));
    home.terminal(&shop, &shop);
    home.task(&shop, &asks, FAKE);

    let mut w = home.open(cx);
    w.start(2);
    w.update(|ws, window, cx| {
        ws.select_task(2, window, cx);
        ws.open_shell(window, cx);
        ws.select_task(1, window, cx);
    });
    w.wait("cwd=");
    w.leave();
    let asking = |ws: &Workspace, cx: &gpui::App| view(ws, cx, 2, 0).status() == Status::NeedsReply;
    show(&asks, MENU);
    w.until("a pergunta", asking);
    for _ in 0..3 {
        // Um redesenho que apaga a pergunta por um instante.
        show(&asks, "");
        w.until("a pergunta sumir", |ws, cx| !asking(ws, cx));
        show(&asks, MENU);
        w.until("a pergunta voltar", asking);
    }
    assert_eq!(w.told().len(), 1);
    show(&asks, &MENU.replace("a pasta", "senha-secreta"));
    w.until("a outra pergunta", |ws, cx| view(ws, cx, 2, 0).text(0).contains("secreta"));
    let limit = Instant::now() + Duration::from_secs(20);
    while w.told().len() < 2 && Instant::now() < limit {
        w.cx.executor().advance_clock(Duration::from_millis(400));
        std::thread::sleep(Duration::from_millis(20));
    }
    let told = w.told();
    assert_eq!(told.len(), 2, "uma pergunta nova volta a avisar");
    let tab = w.read(|ws, _| ws.terminals[&2].tabs[0].view.entity_id().as_u64());
    for one in &told {
        assert_eq!(one.tag, format!("tarefa-2-aba-{tab}"));
        assert_eq!(one.body, "O terminal está esperando uma resposta.");
    }

    // Uma janela aberta não se fecha por causa do clique.
    w.keys("ctrl-shift-p");
    w.follow();
    assert!(w.read(|ws, _| ws.modal.is_some() && ws.toast.clone().unwrap().text.contains("chamou")));
    assert_eq!(w.front().0, 1);
    w.keys("escape");
    w.follow();
    assert_eq!(w.front(), (2, Some("Agente".into())));
}

#[gpui::test]
fn a_flow_notifies_without_what_the_program_wrote(cx: &mut TestAppContext) {
    let home = Home::new();
    let (shop, other) = (home.folder("loja"), home.folder("outra"));
    std::fs::write(other.join("fala"), MENU).unwrap();
    home.terminal(&shop, &shop);
    home.task(&other, &other, harness::FLOW);
    home.task(&shop, &shop, harness::FLOW);

    let mut w = home.open(cx);
    w.update(|ws, window, cx| ws.select_task(1, window, cx));
    w.leave();
    w.start_flow(2, &other, "tail -n +1 -f fala");
    w.until("a etapa perguntar", |ws, cx| ws.waiting(cx) == 1);
    show(&other, &MENU.replace("a pasta", "o banco"));
    w.until("a segunda pergunta", |ws, cx| {
        let v = view(ws, cx, 2, 0);
        v.text(0).contains("banco") && v.quiet_for() > Duration::from_millis(2500)
    });
    let told = w.told();
    assert_eq!(told.len(), 2);
    assert!(told.iter().all(|n| n.body == "Uma etapa do fluxo está esperando uma resposta."));
    w.follow();
    assert_eq!(w.front(), (2, Some("Testes".into())));

    w.leave();
    w.start_flow(3, &shop, "echo senha-secreta; exit 3");
    w.until("o fluxo chamar", |ws, _| ws.runs[&3].run.needs().next().is_some());
    let last = w.told().pop().unwrap();
    assert_eq!(last.body, "Uma etapa do fluxo parou e precisa de você.");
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
