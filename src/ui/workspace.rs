//! Estado do app e tudo que muda esse estado. O desenho fica nos arquivos ao lado.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use gpui::{
    actions, prelude::*, App, Context, Entity, FocusHandle, KeyBinding, SharedString, Subscription,
    SystemNotification, Task as Job, UniformListScrollHandle, Window,
};

use super::{
    archive::Arquivo,
    commands::Comandos,
    compare::Launcher,
    conflict::Radar,
    control::Control,
    delivery::Entrega,
    flows::{Drag, Editor},
    guests::Guests,
    harnesses::{HarnessForm, VersionCheck},
    kanban::Kanban,
    modals::{Modal, NewTaskForm},
    panels::Panels,
    prefs::{self, Prefs},
    runs::LiveRun,
    widgets::{origin_label, status_label},
};
use gpui_component::input::{InputEvent, InputState};

use crate::{
    commands::proof::Reading,
    flow::model::StepId,
    git::{self, DiffLine, FileChange},
    harness::{self, Harness, Start},
    store::{Project, SavedFlow, Store, Task},
    term::{session, Launch, Origin, Status, TerminalEvent, TerminalView},
};

actions!(
    enxame,
    [
        NewTask,
        AddProject,
        NewShell,
        CloseTab,
        NextTab,
        PreviousTab,
        TogglePalette,
        ToggleChanges,
        ToggleSidebar,
        ShowHarnesses,
        ShowFlows,
        CloseModal,
        NextTask,
        PreviousTask,
        NextWaiting,
        Submit,
        Quit,
        RenameTask,
        RemoveTask,
        OpenFolder,
        ArchiveTask,
        ShowCommands,
    ]
);

/// Alt com um número: vai direto ao terminal daquela posição na barra lateral.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = enxame, no_json)]
pub struct JumpTask(pub usize);

pub fn bind_keys(cx: &mut App) {
    let ws = Some("Workspace");
    let digits = ["alt-1", "alt-2", "alt-3", "alt-4", "alt-5", "alt-6", "alt-7", "alt-8", "alt-9"];
    cx.bind_keys(digits.into_iter().enumerate().map(|(i, k)| KeyBinding::new(k, JumpTask(i), ws)));
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-n", NewTask, ws),
        KeyBinding::new("ctrl-shift-o", AddProject, ws),
        KeyBinding::new("ctrl-shift-t", NewShell, ws),
        KeyBinding::new("ctrl-shift-w", CloseTab, ws),
        KeyBinding::new("ctrl-tab", NextTab, ws),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, ws),
        KeyBinding::new("ctrl-shift-p", TogglePalette, ws),
        KeyBinding::new("ctrl-shift-d", ToggleChanges, ws),
        KeyBinding::new("ctrl-shift-b", ToggleSidebar, ws),
        KeyBinding::new("ctrl-shift-h", ShowHarnesses, ws),
        KeyBinding::new("ctrl-shift-f", ShowFlows, ws),
        KeyBinding::new("ctrl-shift-down", NextTask, ws),
        KeyBinding::new("ctrl-shift-up", PreviousTask, ws),
        KeyBinding::new("ctrl-shift-j", NextWaiting, ws),
        KeyBinding::new("ctrl-shift-r", RenameTask, ws),
        KeyBinding::new("ctrl-shift-e", OpenFolder, ws),
        KeyBinding::new("ctrl-shift-q", Quit, ws),
        KeyBinding::new("ctrl-shift-a", ArchiveTask, ws),
        KeyBinding::new("ctrl-shift-m", ShowCommands, ws),
        KeyBinding::new("escape", CloseModal, Some("Modal")),
        KeyBinding::new("ctrl-enter", Submit, Some("Modal")),
        KeyBinding::new("ctrl-enter", Submit, Some("Modal > Input")),
    ]);
    super::panels::bind_keys(cx);
}

pub struct Paths {
    pub data: PathBuf,
    pub config: PathBuf,
}

impl Paths {
    pub fn discover() -> Result<Self> {
        Ok(Self {
            data: dirs::data_dir().context("sem pasta de dados")?.join("enxame"),
            config: dirs::config_dir().context("sem pasta de configuração")?.join("enxame"),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Task,
    Harnesses,
    Flows,
    /// As tentativas de um mesmo pedido, lado a lado.
    Compare,
    /// O quadro de tarefas de um projeto.
    Kanban,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Divider {
    Sidebar,
    Changes,
}

/// Para que serve uma aba.
#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    Agent,
    Shell,
    /// Um comando do projeto, com o nome dele.
    Command(String),
    /// Uma etapa do fluxo, com o nome dela.
    Step(StepId, String),
}

pub struct Tab {
    pub view: Entity<TerminalView>,
    pub agent: bool,
    pub step: Option<StepId>,
    pub label: SharedString,
    _sub: Subscription,
}

#[derive(Default)]
pub struct Terminals {
    pub tabs: Vec<Tab>,
    pub active: usize,
    shells: usize,
}

#[derive(Default)]
pub struct Changes {
    /// `None` enquanto não carregou; `Err` quando não dá para ler.
    pub files: Option<Result<Vec<FileChange>, SharedString>>,
    pub selected: Option<String>,
    pub lines: std::rc::Rc<Vec<DiffLine>>,
    /// O código de agora, para saber quais verificações ainda valem.
    pub version: Reading,
}

#[derive(Clone)]
pub struct Toast {
    pub text: SharedString,
    pub error: bool,
    /// Um botão no próprio aviso, como “Desfazer”.
    pub action: Option<(SharedString, ToastRun)>,
}

pub type ToastRun = std::rc::Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

/// O nome de um terminal sendo editado na própria barra lateral.
pub struct Renaming {
    pub task: i64,
    pub input: Entity<InputState>,
    _sub: Subscription,
}

pub struct Workspace {
    pub focus: FocusHandle,
    pub modal_focus: FocusHandle,
    pub paths: Paths,
    pub store: Store,
    pub harnesses: Vec<Harness>,
    /// `None` enquanto o PATH do shell ainda está sendo lido.
    pub installed: Option<HashMap<String, PathBuf>>,
    /// Só a última busca vale: uma resposta antiga falaria de outro comando.
    detect_job: Option<Job<()>>,
    /// As versões que a pessoa pediu para ver, por agente.
    pub versions: HashMap<String, VersionCheck>,
    pub projects: Vec<Project>,
    pub tasks: Vec<Task>,
    /// Cada terminal aberto por um agente, e quem o abriu.
    pub openers: HashMap<i64, i64>,
    pub terminals: HashMap<i64, Terminals>,
    pub totals: HashMap<i64, (usize, usize)>,
    pub active: Option<i64>,
    pub page: Page,
    pub modal: Option<Modal>,
    pub forms: Vec<HarnessForm>,
    pub flows: Vec<SavedFlow>,
    pub editor: Option<Editor>,
    pub board_drag: Option<Drag>,
    pub runs: HashMap<i64, LiveRun>,
    /// Só existe enquanto algum fluxo está andando.
    pub runs_job: Option<Job<()>>,
    opened_at: std::time::Instant,
    pub toast: Option<Toast>,
    /// O aviso que está saindo da tela.
    pub toast_leaving: Option<Toast>,
    pub sidebar_open: bool,
    pub changes_open: bool,
    /// Quando o painel foi aberto pela pessoa: só aí ele desliza.
    pub changes_opened: Option<std::time::Instant>,
    pub changes: Changes,
    pub delivery: Entrega,
    pub diff_scroll: UniformListScrollHandle,
    pub sidebar_width: f32,
    /// Projetos recolhidos na barra lateral.
    pub collapsed: HashSet<i64>,
    /// Ao abrir o app a barra já está no lugar; só desliza quando a pessoa a reabre.
    pub sidebar_reopened: bool,
    /// Tarefas acima deste `id` nasceram nesta sessão e entram com movimento.
    pub last_known_task: i64,
    pub changes_width: f32,
    pub dragging: Option<Divider>,
    pub renaming: Option<Renaming>,
    /// Alt está apertado: a barra lateral mostra os números.
    pub numbering: bool,
    pub start: Launcher,
    pub archive: Arquivo,
    pub radar: Radar,
    pub guests: Guests,
    pub kanban: Kanban,
    pub commands: Comandos,
    pub panels: Panels,
    /// O que já está gravado, para só escrever quando algo mudar.
    saved: Prefs,
    /// Fechar um agente no meio do trabalho exige um segundo pedido.
    close_armed: Option<(gpui::EntityId, Instant)>,
    toast_job: Option<Job<()>>,
    prefs_job: Option<Job<()>>,
    pub(super) changes_job: Option<Job<()>>,
    _poll: Job<()>,
    /// A porta da tarefa de fluxo à frente e o que se constatou nela.
    pub port: Option<(i64, u16, crate::flow::work::Server)>,
    _ports: Job<()>,
    pub attention: super::attention::Attention,
    pub usage: super::usage::Usage,
    pub control: Control,
}

impl Workspace {
    pub fn new(paths: Paths, window: &mut Window, cx: &mut Context<Self>) -> Result<Self> {
        let store = Store::open(&paths.data.join("enxame.db"))?;
        store.interrupt_proofs()?;
        let (harnesses, warning) = match harness::load(&paths.config.join("harnesses.json")) {
            Ok(h) => (h, None),
            Err(e) => (harness::builtin(), Some(format!("Usando os agentes padrão: {e:#}"))),
        };
        let projects = store.projects()?;
        let (tasks, archive) = Arquivo::split(&store, store.tasks()?)?;
        let prefs = Prefs::load(&paths.data);
        let newest = tasks.last().map(|t| t.id);
        let active = prefs.active.filter(|id| tasks.iter().any(|t| t.id == *id)).or(newest);

        let poll = cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(2500)).await;
            let alive = this.update_in(cx, |this, window, cx| {
                if window.is_window_active() && this.changes_open && this.page == Page::Task {
                    this.refresh_changes(cx);
                }
                if window.is_window_active() {
                    this.refresh_compare(cx);
                }
            });
            if alive.is_err() {
                break;
            }
        });

        let ports = super::runs::watch_port(window, cx);
        let mut this = Self {
            focus: cx.focus_handle(),
            modal_focus: cx.focus_handle(),
            paths,
            store,
            harnesses,
            installed: None,
            detect_job: None,
            versions: HashMap::new(),
            projects,
            tasks,
            terminals: HashMap::new(),
            totals: HashMap::new(),
            openers: HashMap::new(),
            active,
            page: Page::Task,
            modal: None,
            forms: vec![],
            flows: vec![],
            editor: None,
            board_drag: None,
            runs: HashMap::new(),
            runs_job: None,
            opened_at: std::time::Instant::now(),
            toast: None,
            toast_leaving: None,
            changes_opened: None,
            sidebar_open: prefs.sidebar_open,
            changes_open: prefs.changes_open,
            changes: Changes::default(),
            delivery: Entrega::default(),
            diff_scroll: UniformListScrollHandle::new(),
            sidebar_width: prefs.sidebar_width,
            collapsed: prefs.collapsed.iter().copied().collect(),
            sidebar_reopened: false,
            last_known_task: newest.unwrap_or(0),
            changes_width: prefs.changes_width,
            dragging: None,
            renaming: None,
            numbering: false,
            start: Launcher::default(),
            archive,
            radar: Radar::default(),
            guests: Guests::default(),
            kanban: Kanban::default(),
            commands: Comandos::default(),
            panels: Panels::new(cx),
            saved: prefs,
            close_armed: None,
            toast_job: None,
            prefs_job: None,
            changes_job: None,
            _poll: poll,
            port: None,
            _ports: ports,
            attention: Default::default(),
            usage: Default::default(),
            control: Default::default(),
        };
        this.detect(cx);
        this.watch_guests(cx);
        this.load_openers();
        this.load_boards(cx);
        this.load_totals(cx);
        if this.changes_open {
            this.refresh_changes(cx);
        }
        this.load_flows(window, cx)?;
        this.load_groups(cx);
        this.load_prompts(cx);
        this.start_attention(window, cx);
        // Ler a cota executa o Claude e o Codex instalados: um teste não pode fazer isso.
        if !cfg!(test) {
            this.start_usage(window, cx);
        }
        this.start_control(window, cx);
        if let Some(w) = warning {
            this.say(w, true, cx);
        }
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.may_quit(window, cx)).unwrap_or(true)
        });
        // O ponto que respira para quando a janela sai da frente e volta com ela.
        cx.observe_window_activation(window, |this, window, cx| {
            // Alt Tab leva o foco embora sem avisar que a tecla foi solta.
            this.numbering = false;
            if window.is_window_active() && this.modal.is_none() && this.page == Page::Task {
                if let Some(tab) = this.active_tab() {
                    tab.view.clone().update(cx, |v, cx| v.mark_seen(cx));
                }
            }
            // Atrás de outra janela o painel não acompanha o código: um “passou” antigo não
            // pode receber a pessoa de volta.
            if window.is_window_active() && this.changes_open && this.page == Page::Task {
                this.refresh_changes(cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe_window_bounds(window, |this, window, cx| this.remember_window(window, cx))
            .detach();
        cx.observe_self(|this, cx| this.remember(cx)).detach();
        // Clicar na notificação leva ao terminal que chamou.
        let (weak, handle) = (cx.entity().downgrade(), window.window_handle());
        cx.on_system_notification_response(move |response, cx| {
            let Some(id) = response.tag.strip_prefix("tarefa-").and_then(|t| t.parse().ok()) else {
                return;
            };
            let weak = weak.clone();
            cx.defer(move |cx| {
                handle
                    .update(cx, |_, window, cx| {
                        window.activate_window();
                        weak.update(cx, |this, cx| {
                            if this.modal.is_none() && this.task(id).is_some() {
                                this.select_task(id, window, cx);
                            }
                        })
                        .ok();
                    })
                    .ok();
            });
        });
        window.focus(&this.focus, cx);
        Ok(this)
    }

    // ---- consultas ----

    pub fn task(&self, id: i64) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    pub fn active_task(&self) -> Option<&Task> {
        self.task(self.active?)
    }

    pub fn project(&self, id: i64) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    pub fn harness(&self, id: &str) -> Harness {
        if id == harness::TERMINAL {
            return harness::terminal();
        }
        if id == harness::FLOW {
            return harness::flow();
        }
        self.harnesses.iter().find(|h| h.id == id).cloned().unwrap_or_else(|| Harness {
            id: id.into(),
            name: id.into(),
            command: id.into(),
            ..Default::default()
        })
    }

    pub fn is_installed(&self, id: &str) -> bool {
        id == harness::TERMINAL || self.installed.as_ref().is_none_or(|m| m.contains_key(id))
    }

    pub fn status(&self, task: i64, cx: &App) -> Option<Status> {
        if let Some(live) = self.runs.get(&task) {
            return Some(live.status());
        }
        let tab = self.terminals.get(&task)?.tabs.iter().find(|t| t.agent)?;
        Some(tab.view.read(cx).status())
    }

    /// De onde veio o estado do agente. Um fluxo não tem: ele não depende de palpite.
    pub fn origin(&self, task: i64, cx: &App) -> Option<Origin> {
        if self.runs.contains_key(&task) {
            return None;
        }
        self.terminals.get(&task)?.tabs.iter().find(|t| t.agent)?.view.read(cx).origin()
    }

    /// O estado em palavras, com a origem dele.
    pub fn status_text(&self, task: i64, cx: &App) -> SharedString {
        let status = self.status(task, cx);
        if status.is_none() || self.runs.contains_key(&task) {
            return status_label(status);
        }
        origin_label(self.origin(task, cx))
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        let id = self.active.filter(|_| !self.picking())?;
        // Com o quadro do fluxo à frente, nenhum terminal recebe teclas.
        if self.runs.get(&id).is_some_and(|r| r.overview) {
            return None;
        }
        let t = self.terminals.get(&id)?;
        t.tabs.get(t.active)
    }

    /// Ordem em que as tarefas aparecem na barra lateral.
    pub fn ordered_tasks(&self) -> Vec<i64> {
        self.projects
            .iter()
            .flat_map(|p| self.tasks_in(p.id).into_iter().map(|(t, _)| t.id))
            .collect()
    }

    /// Os terminais de um projeto, com cada ajudante logo abaixo de quem o abriu.
    pub fn tasks_in(&self, project: i64) -> Vec<(&Task, bool)> {
        let all: Vec<_> = self.tasks.iter().filter(|t| t.project_id == project).collect();
        // Sem quem o abriu na lista, o ajudante fica como os outros.
        let opener = |t: &Task| {
            let by = self.openers.get(&t.id)?;
            all.iter().any(|o| o.id == *by).then_some(*by)
        };
        let mut out = vec![];
        for t in all.iter().filter(|t| opener(t).is_none()) {
            out.push((*t, false));
            let helpers = all.iter().filter(|h| opener(h) == Some(t.id));
            out.extend(helpers.map(|h| (*h, true)));
        }
        out
    }

    /// Os terminais à vista na barra lateral: são eles que Alt com número alcança.
    pub fn visible_tasks(&self) -> Vec<i64> {
        let shown =
            |id: &i64| self.task(*id).is_some_and(|t| !self.collapsed.contains(&t.project_id));
        self.ordered_tasks().into_iter().filter(shown).collect()
    }

    /// Quantos terminais, fora o que está à frente, esperam a pessoa.
    pub fn waiting(&self, cx: &App) -> usize {
        let front = self.active.filter(|_| self.page == Page::Task);
        self.tasks
            .iter()
            .filter(|t| Some(t.id) != front && Some(t.id) != self.task_beside())
            .filter(|t| matches!(self.status(t.id, cx), Some(Status::NeedsReply | Status::Done)))
            .count()
    }

    // ---- memória da janela ----

    fn remember_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = window.window_bounds();
        let mut next = self.saved.clone();
        next.maximized = matches!(now, gpui::WindowBounds::Maximized(_));
        if let gpui::WindowBounds::Windowed(b) = now {
            // Ao abrir, o sistema às vezes soma a sombra ao tamanho pedido, conforme quem
            // termina primeiro. Sem desfazer isso, a janela cresceria a cada abertura.
            let shadow = window.client_inset().map_or(0., |i| 2. * f32::from(i));
            let opening = self.opened_at.elapsed() < Duration::from_secs(2);
            let size = (b.size.width.into(), b.size.height.into());
            if opening && prefs::grew_by_shadow((next.width, next.height), size, shadow) {
                window.resize(gpui::size(gpui::px(next.width), gpui::px(next.height)));
                return;
            }
            (next.width, next.height) = (b.size.width.into(), b.size.height.into());
        }
        self.write_prefs(next, cx);
    }

    fn remember(&mut self, cx: &mut Context<Self>) {
        // No meio do arraste a largura muda a cada quadro; grava ao soltar.
        if self.dragging.is_some() {
            return;
        }
        let next = Prefs {
            sidebar_open: self.sidebar_open,
            sidebar_width: self.sidebar_width,
            changes_open: self.changes_open,
            changes_width: self.changes_width,
            active: self.active,
            collapsed: self.collapsed.iter().copied().collect(),
            ..self.saved.clone()
        };
        self.write_prefs(next, cx);
    }

    /// A última escolha no formulário; sem ela, o que o terminal mais novo roda.
    pub fn usual_harness(&self) -> Option<String> {
        let newest = || self.tasks.iter().rev().map(|t| &t.harness).find(|h| *h != harness::FLOW);
        self.saved.last_harness.as_ref().or_else(newest).cloned()
    }

    pub fn remember_harness(&mut self, id: String, cx: &mut Context<Self>) {
        self.write_prefs(Prefs { last_harness: Some(id), ..self.saved.clone() }, cx);
    }

    /// Espera um instante antes de gravar: redimensionar gera dezenas de mudanças.
    fn write_prefs(&mut self, next: Prefs, cx: &mut Context<Self>) {
        if next == self.saved {
            return;
        }
        self.saved = next;
        self.prefs_job = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            this.update(cx, |this, _| this.flush_prefs()).ok();
        }));
    }

    fn flush_prefs(&self) {
        // Perder a largura da barra não merece interromper ninguém.
        if let Err(e) = self.saved.save(&self.paths.data) {
            eprintln!("enxame: não gravei o estado da janela: {e:#}");
        }
    }

    // ---- avisos ----

    pub fn say(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        self.toast = Some(Toast { text: text.into(), error, action: None });
        self.expire_toast(Duration::from_secs(if error { 8 } else { 4 }), cx);
    }

    /// Um aviso com botão, que fica mais tempo para dar para clicar.
    pub fn say_with(
        &mut self,
        text: impl Into<SharedString>,
        label: &'static str,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let action = Some((label.into(), std::rc::Rc::new(run) as ToastRun));
        self.toast = Some(Toast { text: text.into(), error: false, action });
        self.expire_toast(Duration::from_secs(8), cx);
    }

    fn expire_toast(&mut self, time: Duration, cx: &mut Context<Self>) {
        self.toast_leaving = None;
        self.toast_job = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            this.update(cx, |this, cx| this.dismiss_toast(cx)).ok();
        }));
        cx.notify();
    }

    /// Tira o aviso, deixando-o desenhado só enquanto sai.
    pub fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        let Some(toast) = self.toast.take() else { return };
        self.toast_leaving = Some(toast);
        self.toast_job = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(220)).await;
            this.update(cx, |this, cx| {
                this.toast_leaving = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    // ---- agentes ----

    pub fn detect(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<(String, String)> =
            self.harnesses.iter().map(|h| (h.id.clone(), h.command.clone())).collect();
        self.detect_job = Some(cx.spawn(async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    let path = harness::login_path();
                    wanted
                        .into_iter()
                        .filter_map(|(id, cmd)| Some((id, harness::find_program(&cmd, path)?)))
                        .collect::<HashMap<_, _>>()
                })
                .await;
            this.update(cx, |this, cx| {
                // Outro caminho é outro programa: a versão lida antes não é a dele.
                this.versions.retain(|id, check| found.get(id) == Some(&check.path));
                this.installed = Some(found);
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn open_terminal(
        &mut self,
        task: i64,
        mut launch: Launch,
        role: Role,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !launch.cwd.is_dir() {
            anyhow::bail!("a pasta {} não existe mais", launch.cwd.display());
        }
        self.give_control(task, &mut launch);
        // Numa cópia de fluxo, o terminal sabe a porta sugerida a ela.
        if let Some(port) = crate::flow::work::port_of(&launch.cwd) {
            launch.env.push(("PORTA".into(), port.to_string()));
        }
        let parts = TerminalView::prepare(&launch)?;
        let view = cx.new(|cx| TerminalView::new(parts, cx));
        let sub = cx.subscribe_in(&view, window, move |this, view, event, window, cx| {
            let TerminalEvent::StatusChanged(status) = event;
            this.on_status(task, view.entity_id(), *status, window, cx);
        });
        let set = self.terminals.entry(task).or_default();
        let label = match &role {
            Role::Agent => "Agente".into(),
            Role::Step(_, name) | Role::Command(name) => name.clone().into(),
            Role::Shell => {
                set.shells += 1;
                format!("Terminal {}", set.shells).into()
            }
        };
        let step = if let Role::Step(id, _) = role { Some(id) } else { None };
        let tab = Tab { view, agent: role == Role::Agent, step, label, _sub: sub };
        // Um agente aberto a pedido de outro começa ao fundo. Uma verificação também, se a
        // pessoa saiu dali enquanto o código era lido.
        let behind = match role {
            Role::Agent => self.active != Some(task),
            Role::Command(_) => self.active != Some(task) || self.page != Page::Task,
            _ => false,
        };
        // Uma aba pedida pela pessoa entra no painel em foco.
        self.panels.request |= !behind && !matches!(role, Role::Step(..));
        match role {
            Role::Agent => {
                set.tabs.retain(|t| !t.agent);
                set.tabs.insert(0, tab);
                set.active = 0;
            }
            Role::Shell | Role::Command(_) => {
                set.tabs.push(tab);
                set.active = set.tabs.len() - 1;
                if let Some(live) = self.runs.get_mut(&task) {
                    live.overview = false;
                }
            }
            // Uma etapa abre em segundo plano: não troca de aba nem rouba o teclado.
            Role::Step(..) => {
                match set.tabs.iter().position(|t| t.step == step) {
                    Some(at) => {
                        let focused = set.tabs[at].view.read(cx).focus.is_focused(window);
                        let focus = tab.view.read(cx).focus.clone();
                        set.tabs[at] = tab;
                        if focused {
                            window.focus(&focus, cx);
                        }
                    }
                    None => set.tabs.push(tab),
                }
                cx.notify();
                return Ok(());
            }
        }
        if !behind {
            self.focus_terminal(window, cx);
        }
        cx.notify();
        Ok(())
    }

    fn short_prompt(&self, shell: &str, task: &Task) -> Option<harness::ShellSetup> {
        let project = self.project(task.project_id)?;
        harness::short_prompt(shell, &self.paths.data, &task.dir, &project.path)
    }

    pub fn start_agent(
        &mut self,
        id: i64,
        start: Start,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.task(id).cloned() else { return };
        let h = self.harness(&task.harness);
        let program = harness::expand_home(&h.command).to_string_lossy().into_owned();
        let (args, env) = Some(&task)
            .filter(|t| t.harness == harness::TERMINAL)
            .and_then(|t| self.short_prompt(&program, t))
            .unwrap_or_else(|| (h.arguments(start), vec![]));
        // Ler o PATH do shell pode levar segundos na primeira vez. Um terminal puro não
        // espera por ele: a primeira tecla se perderia.
        let path = if task.harness == harness::TERMINAL && self.installed.is_none() {
            std::env::var("PATH").unwrap_or_default()
        } else {
            harness::login_path().into()
        };
        let launch = Launch {
            program,
            args,
            cwd: task.dir,
            path_env: Some(path),
            env,
            unset_env: h.unset_env(),
        };
        if let Err(e) = self.open_terminal(id, launch, Role::Agent, window, cx) {
            self.say(format!("{} não abriu: {e:#}", h.name), true, cx);
        }
    }

    /// Uma aba na pasta da tarefa; sem tarefa à frente, um shell no projeto.
    pub fn open_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.active_task().cloned() else {
            match self.projects.first().map(|p| p.id) {
                Some(project) => self.open_project_shell(project, window, cx),
                None => self.open_add_project(window, cx),
            }
            return;
        };
        self.page = Page::Task;
        let program = harness::shell();
        let (args, env) = self.short_prompt(&program, &task).unwrap_or_default();
        let launch =
            Launch { program, args, cwd: task.dir, path_env: None, env, unset_env: vec![] };
        if let Err(e) = self.open_terminal(task.id, launch, Role::Shell, window, cx) {
            self.say(format!("O terminal não abriu: {e:#}"), true, cx);
        }
    }

    /// Um shell na pasta do projeto, sem formulário. Tudo na mesma volta: a tecla
    /// seguinte ao clique já é dele.
    pub fn open_project_shell(
        &mut self,
        project: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dir) = self.project(project).map(|p| p.path.clone()) else { return };
        if !dir.is_dir() {
            self.say(format!("A pasta {} não existe mais.", dir.display()), true, cx);
            return;
        }
        let mut task = Task {
            id: 0,
            project_id: project,
            title: harness::terminal().name,
            harness: harness::TERMINAL.into(),
            model: None,
            dir,
            branch: None,
            base_commit: None,
        };
        if let Err(e) = self.store.add_task(&mut task) {
            self.say(format!("O terminal não abriu: {e:#}"), true, cx);
            return;
        }
        // Um shell avulso não muda o agente que o formulário sugere.
        if let Some(usual) = self.usual_harness() {
            self.remember_harness(usual, cx);
        }
        let id = task.id;
        self.tasks.push(task);
        self.select_task(id, window, cx);
    }

    fn on_status(
        &mut self,
        task: i64,
        view: gpui::EntityId,
        status: Status,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(set) = self.terminals.get(&task) else { return };
        let Some(index) = set.tabs.iter().position(|t| t.view.entity_id() == view) else { return };
        if let Some(step) = set.tabs[index].step {
            // O terminal ainda está no meio da própria atualização.
            cx.defer_in(window, move |this, window, cx| {
                this.on_step_status(task, step, view, status, window, cx)
            });
            return;
        }
        if !set.tabs[index].agent {
            // Um shell encerrado com `exit` fecha a própria aba; a de um comando fica,
            // mostrando o resultado.
            if let Status::Exited(code) = status {
                if self.commands.is_command(view) {
                    let view = set.tabs[index].view.clone();
                    // O terminal ainda está no meio da própria atualização.
                    let weak = cx.entity().downgrade();
                    cx.defer(move |cx| {
                        weak.update(cx, |this, cx| this.command_ended(&view, code, cx)).ok();
                    });
                    self.refresh_totals(task, cx);
                    cx.notify();
                } else {
                    self.remove_tab(task, index, window, cx);
                }
            }
            return;
        }
        let watching = (self.active == Some(task) && set.active == index && !self.picking()
            || self.visible_beside() == Some(view))
            && self.page == Page::Task
            && window.is_window_active();
        match status {
            Status::Done if watching => {
                let view = set.tabs[index].view.clone();
                // O terminal ainda está no meio da própria atualização.
                cx.defer(move |cx| view.update(cx, |v, cx| v.mark_seen(cx)));
            }
            Status::Done | Status::NeedsReply if !window.is_window_active() => {
                let title = self.task(task).map(|t| t.title.clone()).unwrap_or_default();
                let body = match status {
                    Status::Done => "O terminal parou de escrever. Pode ter terminado.",
                    _ => "O terminal está esperando uma resposta.",
                };
                cx.show_system_notification(SystemNotification {
                    tag: format!("tarefa-{task}").into(),
                    title: title.into(),
                    body: body.into(),
                    actions: vec![],
                });
                window.request_attention();
            }
            _ => {}
        }
        if status != Status::Working {
            self.refresh_totals(task, cx);
            if self.active == Some(task) && self.changes_open {
                self.refresh_changes(cx);
            }
        }
        cx.notify();
    }

    // ---- abas ----

    pub fn focus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Uma operação que termina ao fundo não tira o teclado da janela aberta.
        if self.modal.is_some() {
            return;
        }
        let handle = match (self.page, self.active_tab()) {
            (Page::Task, Some(tab)) => {
                tab.view.update(cx, |v, cx| v.mark_seen(cx));
                tab.view.read(cx).focus.clone()
            }
            (Page::Task, None) if self.picking() => self.picker_handle(),
            _ => self.focus.clone(),
        };
        window.focus(&handle, cx);
    }

    pub fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.panels.request = true;
        if let Some(set) = self.active.and_then(|id| self.terminals.get_mut(&id)) {
            set.active = index.min(set.tabs.len().saturating_sub(1));
        }
        if let Some(live) = self.active.and_then(|id| self.runs.get_mut(&id)) {
            live.overview = false;
        }
        self.focus_terminal(window, cx);
        cx.notify();
    }

    pub fn cycle_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(set) = self.active.and_then(|id| self.terminals.get(&id)) else { return };
        if !set.tabs.is_empty() {
            let n = set.tabs.len() as isize;
            self.select_tab((set.active as isize + step).rem_euclid(n) as usize, window, cx);
        }
    }

    pub fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active else { return };
        let Some(tab) = self.terminals.get(&id).and_then(|s| s.tabs.get(index)) else { return };
        let busy =
            (tab.agent || tab.step.is_some()) && tab.view.read(cx).status() == Status::Working;
        let armed = self.close_armed.take().is_some_and(|(t, at)| {
            t == tab.view.entity_id() && at.elapsed() < Duration::from_secs(4)
        });
        if busy && !armed {
            self.close_armed = Some((tab.view.entity_id(), Instant::now()));
            self.say("O terminal está trabalhando. Feche de novo para interromper.", false, cx);
            return;
        }
        self.remove_tab(id, index, window, cx);
    }

    pub fn remove_tab(
        &mut self,
        task: i64,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(set) = self.terminals.get_mut(&task) else { return };
        if set.active == index || set.tabs.len() == 1 {
            if let Some(live) = self.runs.get_mut(&task) {
                live.overview = true;
            }
        }
        set.tabs.remove(index);
        if set.active > index || set.active >= set.tabs.len() {
            set.active = set.active.saturating_sub(1);
        }
        if set.tabs.is_empty() {
            self.terminals.remove(&task);
        }
        self.drop_proofs();
        if self.active == Some(task) && self.modal.is_none() {
            self.focus_terminal(window, cx);
        }
        cx.notify();
    }

    // ---- tarefas ----

    pub fn select_task(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.request_task(id);
        if self.active != Some(id) {
            self.active = Some(id);
            self.changes = Changes::default();
            self.changes_job = None;
            if self.changes_open {
                self.refresh_changes(cx);
            }
        }
        // A tarefa escolhida nunca fica escondida num projeto recolhido.
        if let Some(project) = self.task(id).map(|t| t.project_id) {
            self.collapsed.remove(&project);
        }
        self.page = Page::Task;
        if let Some(live) = self.runs.get_mut(&id) {
            live.seen = true;
        }
        // Um shell não gasta nada nem perde conversa: abre sozinho. Agente espera o pedido.
        let plain = self.task(id).is_some_and(|t| t.harness == harness::TERMINAL);
        if plain && !self.terminals.contains_key(&id) {
            self.start_agent(id, Start::New { prompt: "", model: None }, window, cx);
        }
        self.focus_terminal(window, cx);
        cx.notify();
    }

    pub fn toggle_project(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&id) {
            self.collapsed.insert(id);
        }
        cx.notify();
    }

    pub fn step_task(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.ordered_tasks();
        if order.is_empty() {
            return;
        }
        let at = order.iter().position(|t| Some(*t) == self.active).unwrap_or(0) as isize;
        let next = (at + step).rem_euclid(order.len() as isize) as usize;
        self.select_task(order[next], window, cx);
    }

    pub fn jump_task(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.visible_tasks().get(index).copied() {
            self.select_task(id, window, cx);
        }
    }

    // ---- nome ----

    pub fn start_rename(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.task(id) else { return };
        let (title, project) = (task.title.clone(), task.project_id);
        self.collapsed.remove(&project);
        if !self.sidebar_open {
            self.sidebar_open = true;
            self.sidebar_reopened = true;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Nome do terminal"));
        input.update(cx, |i, cx| {
            i.set_value(title, window, cx);
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => this.finish_rename(true, true, window, cx),
                // Clicar fora também guarda, mas não puxa o teclado de volta.
                InputEvent::Blur => this.finish_rename(true, false, window, cx),
                _ => {}
            }
        });
        self.renaming = Some(Renaming { task: id, input, _sub: sub });
        cx.notify();
    }

    pub fn finish_rename(
        &mut self,
        keep: bool,
        refocus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Renaming { task, input, .. }) = self.renaming.take() else { return };
        let name = input.read(cx).value().trim().to_string();
        let changed = self.task(task).is_some_and(|t| t.title != name);
        if keep && changed && !name.is_empty() {
            match self.store.rename_task(task, &name) {
                Ok(()) => {
                    if let Some(t) = self.tasks.iter_mut().find(|t| t.id == task) {
                        t.title = name;
                    }
                }
                Err(e) => self.say(format!("Não consegui renomear: {e:#}"), true, cx),
            }
        }
        if refocus {
            self.focus_terminal(window, cx);
        }
        cx.notify();
    }

    pub fn open_folder(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.active_task().map(|t| t.dir.clone()) else { return };
        if dir.is_dir() {
            cx.open_with_system(&dir);
        } else {
            self.say(format!("A pasta {} não existe mais.", dir.display()), true, cx);
        }
    }

    /// Pastas soltas sobre a barra lateral viram projetos.
    pub fn drop_projects(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for path in paths {
            if let Err(e) = self.add_project(path) {
                self.say(format!("Não abri o projeto: {e:#}"), true, cx);
            }
        }
        cx.notify();
    }

    /// Enter numa tela parada faz o que o botão principal dela faz.
    pub fn press_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Task || self.modal.is_some() || self.active_tab().is_some() {
            return;
        }
        let Some(task) = self.active_task().cloned() else {
            self.open_shell(window, cx);
            return;
        };
        if self.runs.contains_key(&task.id) {
            return;
        }
        let start = if self.harness(&task.harness).resume_args.is_empty() {
            Start::New { prompt: "", model: task.model.as_deref() }
        } else {
            Start::Resume { model: task.model.as_deref() }
        };
        self.start_agent(task.id, start, window, cx);
    }

    /// Retoma a conversa com o modelo escolhido para a tarefa.
    pub fn resume_agent(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.task(id).and_then(|t| t.model.clone());
        self.start_agent(id, Start::Resume { model: model.as_deref() }, window, cx);
    }

    /// Pula para a próxima tarefa que espera a pessoa.
    pub fn next_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.ordered_tasks();
        let at = order.iter().position(|t| Some(*t) == self.active).map_or(0, |i| i + 1);
        let next = (0..order.len())
            .map(|i| order[(at + i) % order.len()])
            .find(|id| matches!(self.status(*id, cx), Some(Status::NeedsReply | Status::Done)));
        match next {
            Some(id) => {
                self.select_task(id, window, cx);
                // Quem espera pode estar numa aba que não é a última vista.
                let waits = |s: Status| matches!(s, Status::NeedsReply | Status::Done);
                let tab = self.terminals.get(&id).and_then(|set| {
                    let here = set.tabs.get(set.active)?;
                    let in_front = self.runs.get(&id).is_none_or(|l| !l.overview);
                    if in_front && waits(here.view.read(cx).status()) {
                        return None;
                    }
                    set.tabs.iter().position(|t| {
                        (t.agent || t.step.is_some()) && waits(t.view.read(cx).status())
                    })
                });
                if let Some(tab) = tab {
                    self.select_tab(tab, window, cx);
                }
            }
            None => self.say("Nenhum terminal está esperando você.", false, cx),
        }
    }

    fn close_terminals(&mut self, id: i64, cx: &mut Context<Self>) {
        for tab in self.terminals.remove(&id).into_iter().flat_map(|set| set.tabs) {
            tab.view.update(cx, |v, _| v.close());
        }
        self.drop_proofs();
    }

    /// Fecha a janela que pediu a operação, não outra aberta enquanto ela rodava.
    pub fn close_busy_modal(&mut self) {
        if matches!(
            &self.modal,
            Some(
                Modal::NewTask(NewTaskForm { busy: true, .. })
                    | Modal::RemoveTask { busy: true, .. }
            )
        ) {
            self.modal = None;
        }
        // O pedido de sair pode ter coberto a janela que esperava.
        if let Some(Modal::ConfirmQuit { back, .. }) = &mut self.modal {
            if matches!(back.as_deref(), Some(Modal::NewTask(NewTaskForm { busy: true, .. }))) {
                *back = None;
            }
        }
    }

    /// O erro aparece na janela que pediu; se ela já fechou, num aviso.
    pub fn new_task_failed(&mut self, text: String, cx: &mut Context<Self>) {
        match self.new_task_form().filter(|f| f.busy) {
            Some(form) => {
                form.busy = false;
                form.error = Some(text.into());
            }
            None => self.say(text, true, cx),
        }
    }

    /// Como `new_task_failed`; se a base mudou, mostra a nova e espera outro clique.
    pub fn creation_failed(&mut self, what: &str, e: anyhow::Error, cx: &mut Context<Self>) {
        // O remoto pode ter mudado com a janela aberta: a revisão mostra o de agora.
        if e.is::<crate::flow::work::Unapproved>() {
            self.load_origin(cx);
        }
        let moved = e.is::<git::BaseMoved>() && self.new_task_form().is_some_and(|f| f.busy);
        if moved {
            self.load_base(cx);
            self.new_task_failed(
                "O projeto mudou de commit depois da conferência, e nada foi criado. Confira a \
                 nova base e abra de novo."
                    .into(),
                cx,
            );
        } else {
            self.new_task_failed(format!("{what}: {e:#}"), cx);
        }
    }

    pub fn create_task(
        &mut self,
        project_id: i64,
        harness_id: String,
        model: Option<String>,
        prompt: String,
        name: String,
        // O commit que a pessoa viu; `None` abre na própria pasta.
        base: Option<String>,
        cancel: git::Cancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(project_id).cloned() else { return };
        let model = model.filter(|_| self.harness(&harness_id).takes_model());
        let title = task_title(&name, &prompt, &self.harness(&harness_id).name);
        let title2 = title.clone();
        let root = project.path.clone();
        let asked = cancel.clone();
        let work = cx.background_spawn(async move {
            let made = if let Some(base) = base {
                git::create_worktrees(&project.path, &[title2], &base, &asked)?.pop().transpose()?
            } else {
                None
            };
            anyhow::Ok((project.path, made))
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = work.await;
            this.update_in(cx, |this, window, cx| {
                // Cancelado depois da última conferência: ainda dá para desfazer.
                if cancel.is_set() {
                    if let Ok((_, Some(tree))) = made {
                        cx.background_spawn(async move { git::undo_worktrees(&root, [&tree]) })
                            .detach();
                    }
                    return;
                }
                let saved = made.and_then(|(path, tree)| {
                    let mut task = Task {
                        id: 0,
                        project_id,
                        title,
                        harness: harness_id,
                        model: model.clone(),
                        dir: tree.as_ref().map_or(path, |t| t.path.clone()),
                        branch: tree.as_ref().map(|t| t.branch.clone()),
                        base_commit: tree.map(|t| t.base_commit),
                    };
                    if let Err(e) = this.store.add_task(&mut task) {
                        if let Some(branch) = &task.branch {
                            git::undo_worktree(&root, &task.dir, branch);
                        }
                        return Err(e);
                    }
                    Ok(task)
                });
                match saved {
                    Ok(task) => {
                        let id = task.id;
                        this.tasks.push(task);
                        this.link_started(id, cx);
                        this.close_busy_modal();
                        this.select_task(id, window, cx);
                        if !this.terminals.contains_key(&id) {
                            this.start_agent(
                                id,
                                Start::New { prompt: &prompt, model: model.as_deref() },
                                window,
                                cx,
                            );
                        }
                    }
                    Err(e) => this.creation_failed("Não consegui criar", e, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Tira a tarefa da lista e, se ela tiver worktree, apaga a pasta. A branch fica.
    pub fn remove_task(
        &mut self,
        id: i64,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.any_task(id).cloned() else { return };
        let Some(project) = self.project(task.project_id).cloned() else { return };
        // Parado, o fluxo não estranha os terminais que vão fechar agora.
        if let Some(live) = self.runs.get_mut(&id) {
            live.run.pause();
        }
        self.close_terminals(id, cx);
        let mut dirs = self.task_dirs(id);
        let isolated = task.branch.is_some();
        let work = cx.background_spawn(async move {
            if !isolated {
                return Ok(());
            }
            session::wait_closed();
            // Confere todas antes de apagar a primeira: nada sai pela metade.
            if !force {
                for dir in dirs.iter().filter(|d| d.exists()) {
                    if git::loss(dir)?.is_work() {
                        anyhow::bail!("há trabalho novo em {}; confira antes", dir.display());
                    }
                }
            }
            // O tronco por último: se um caminho falhar, a tarefa continua na lista.
            dirs.reverse();
            for dir in dirs {
                git::remove_worktree(&project.path, &dir, force)?;
            }
            Ok(())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                match result.and_then(|_| this.store.remove_task(id)) {
                    Ok(()) => {
                        this.tasks.retain(|t| t.id != id);
                        this.archive.list.retain(|t| t.id != id);
                        this.forget_files(id, cx);
                        this.totals.remove(&id);
                        this.runs.remove(&id);
                        this.delivery.forget(id);
                        this.close_busy_modal();
                        if this.active == Some(id) {
                            this.active = None;
                            this.changes = Changes::default();
                            if let Some(next) = this.ordered_tasks().last().copied() {
                                this.select_task(next, window, cx);
                            } else {
                                this.focus_terminal(window, cx);
                            }
                        } else {
                            this.focus_terminal(window, cx);
                        }
                        this.after_removal(id, window, cx);
                        if let Some(branch) = task.branch {
                            this.say(
                                format!(
                                    "Terminal removido. A branch {branch} continua no projeto."
                                ),
                                false,
                                cx,
                            );
                        }
                    }
                    Err(e) => {
                        this.close_busy_modal();
                        this.cancel_removals();
                        this.say(format!("Não removi o terminal: {e:#}"), true, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- projetos ----

    pub fn add_project(&mut self, path: &Path) -> Result<i64> {
        let path = path
            .canonicalize()
            .with_context(|| format!("não encontrei a pasta {}", path.display()))?;
        if !path.is_dir() {
            anyhow::bail!("{} não é uma pasta", path.display());
        }
        let root = git::repo_root(&path).unwrap_or(path);
        if let Some(p) = self.projects.iter().find(|p| p.path == root) {
            return Ok(p.id);
        }
        let name = root.file_name().map_or("projeto".into(), |n| n.to_string_lossy().into_owned());
        let project = self.store.add_project(&name, &root)?;
        let id = project.id;
        self.projects.push(project);
        Ok(id)
    }

    pub fn remove_project(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.tasks.iter().any(|t| t.project_id == id) {
            self.say("Remova antes os terminais deste projeto.", false, cx);
            return;
        }
        if let Some(why) = self.archived_block(id) {
            self.say(why, false, cx);
            return;
        }
        match self.store.remove_project(id) {
            Ok(()) => {
                self.projects.retain(|p| p.id != id);
                self.kanban.boards.remove(&id);
                self.collapsed.remove(&id);
            }
            Err(e) => self.say(format!("Não removi o projeto: {e:#}"), true, cx),
        }
        cx.notify();
    }

    // ---- alterações ----

    pub fn toggle_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changes_open = !self.changes_open;
        if self.changes_open {
            self.changes_opened = Some(std::time::Instant::now());
            self.page = Page::Task;
            // Fechado, o painel não acompanhava o código.
            self.changes.version = Reading::Pending;
            self.refresh_changes(cx);
        }
        if self.modal.is_none() {
            self.focus_terminal(window, cx);
        }
        cx.notify();
    }

    fn load_totals(&mut self, cx: &mut Context<Self>) {
        for id in self.tasks.iter().filter(|t| t.branch.is_some()).map(|t| t.id).collect::<Vec<_>>()
        {
            self.refresh_totals(id, cx);
        }
    }

    pub fn refresh_totals(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(task) = self.task(id).cloned() else { return };
        let work = cx.background_spawn(async move { read_changes(&task) });
        cx.spawn(async move |this, cx| {
            if let Ok(files) = work.await {
                this.update(cx, |this, cx| {
                    this.totals.insert(id, sum(&files));
                    this.note_files(id, &files, true, cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        self.refresh_delivery(cx);
        if self.changes_job.is_some() {
            return;
        }
        let Some(task) = self.active_task().cloned() else { return };
        let id = task.id;
        let selected = self.changes.selected.clone();
        // Sem verificação escolhida, não há o que conferir.
        let checks = self.has_checks(task.project_id);
        let work = cx.background_spawn(async move {
            let files = read_changes(&task)?;
            let version = match checks.then(|| read_version(&task)) {
                Some(Ok(version)) => Reading::At(version),
                Some(Err(_)) => Reading::Unreadable,
                None => Reading::Pending,
            };
            let file = files
                .iter()
                .find(|f| Some(&f.path) == selected.as_ref())
                .or(files.first())
                .cloned();
            let lines = match &file {
                Some(f) => git::file_diff(&task.dir, &base_of(&task), f)?,
                None => vec![],
            };
            anyhow::Ok((files, file.map(|f| f.path), lines, version))
        });
        self.changes_job = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.changes_job = None;
                if this.active != Some(id) {
                    return;
                }
                match result {
                    Ok((files, selected, lines, version)) => {
                        this.totals.insert(id, sum(&files));
                        this.note_files(id, &files, false, cx);
                        let same = this.changes.version == version
                            && this.changes.selected == selected
                            && *this.changes.lines == lines
                            && matches!(&this.changes.files, Some(Ok(f)) if *f == files);
                        if same {
                            return;
                        }
                        this.changes.files = Some(Ok(files));
                        this.changes.selected = selected;
                        this.changes.lines = lines.into();
                        this.changes.version = version;
                    }
                    Err(e) => {
                        this.changes = Changes {
                            files: Some(Err(format!("{e:#}").into())),
                            version: Reading::Unreadable,
                            ..Default::default()
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn select_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.changes.selected = Some(path);
        // O diff do arquivo anterior não pode aparecer sob o nome deste.
        self.changes.lines = Default::default();
        self.diff_scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        self.changes_job = None;
        self.refresh_changes(cx);
        cx.notify();
    }

    // ---- sair ----

    /// Inclui o que não aparece no estado do terminal: abas extras e etapas de um fluxo
    /// em que outra já espera a pessoa.
    pub fn anything_working(&self, task: i64, cx: &gpui::App) -> bool {
        let tabs = self.terminals.get(&task).into_iter().flat_map(|s| &s.tabs);
        self.status(task, cx) == Some(Status::Working)
            || tabs.into_iter().any(|t| t.view.read(cx).status() == Status::Working)
    }

    fn may_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let working = self.tasks.iter().filter(|t| self.anything_working(t.id, cx)).count();
        if working == 0 {
            return true;
        }
        if !matches!(self.modal, Some(Modal::ConfirmQuit { .. })) {
            let back = self.modal.take().map(Box::new);
            self.open_modal(Modal::ConfirmQuit { working, back }, window, cx);
        }
        false
    }

    pub fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_quit(window, cx) {
            self.shutdown(cx);
        }
    }

    pub fn shutdown(&mut self, cx: &mut Context<Self>) {
        self.flush_prefs();
        for id in self.terminals.keys().copied().collect::<Vec<_>>() {
            self.close_terminals(id, cx);
        }
        session::wait_closed();
        cx.defer(|cx| cx.quit());
    }
}

/// Compara com o ponto de partida do worktree; sem worktree, com o último commit.
pub(super) fn base_of(task: &Task) -> String {
    task.base_commit.clone().unwrap_or_else(|| "HEAD".into())
}

pub(super) fn read_version(task: &Task) -> Result<git::Version> {
    git::version(&task.dir, &base_of(task))
}

pub(super) fn read_changes(task: &Task) -> Result<Vec<FileChange>> {
    if !task.dir.is_dir() {
        anyhow::bail!("A pasta {} não existe mais.", task.dir.display());
    }
    if git::repo_root(&task.dir).is_none() {
        anyhow::bail!("Esta pasta não usa git, então não há o que comparar.");
    }
    git::changes(&task.dir, &base_of(task))
}

fn sum(files: &[FileChange]) -> (usize, usize) {
    files.iter().fold((0, 0), |(a, r), f| (a + f.added, r + f.removed))
}

pub fn task_title(name: &str, prompt: &str, harness: &str) -> String {
    let name = name.trim();
    if !name.is_empty() {
        return name.chars().take(80).collect();
    }
    let first = prompt.trim().lines().next().unwrap_or("").trim();
    if first.is_empty() && harness == harness::terminal().name {
        return harness.into();
    }
    if first.is_empty() {
        return format!("Sessão {harness}");
    }
    let mut out = String::new();
    for word in first.split_whitespace() {
        if !out.is_empty() && out.chars().count() + word.chars().count() > 44 {
            out.push('…');
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.chars().take(80).collect()
}

#[cfg(test)]
mod tests {
    use super::task_title;

    #[test]
    fn titles() {
        assert_eq!(task_title(" Login ", "x", "Codex"), "Login");
        assert_eq!(task_title("", "", "Codex"), "Sessão Codex");
        assert_eq!(task_title("", "", "Terminal"), "Terminal");
        assert_eq!(task_title("", "corrigir o botão\nmais", "Codex"), "corrigir o botão");
        let long =
            task_title("", "adicionar testes de integração para o módulo de pagamentos", "C");
        assert!(long.ends_with('…') && long.chars().count() <= 46, "{long}");
    }
}
