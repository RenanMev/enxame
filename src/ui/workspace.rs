//! Estado do app e tudo que muda esse estado. O desenho fica nos arquivos ao lado.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use gpui::{
    actions, prelude::*, App, Context, Entity, FocusHandle, KeyBinding,
    SharedString, Subscription, SystemNotification, Task as Job, UniformListScrollHandle, Window,
};

use super::{harnesses::HarnessForm, modals::Modal};
use crate::{
    git::{self, DiffLine, FileChange},
    harness::{self, Harness, Start},
    store::{Project, Store, Task},
    term::{Launch, Status, TerminalEvent, TerminalView},
};

actions!(enxame, [
    NewTask, AddProject, NewShell, CloseTab, NextTab, PreviousTab, TogglePalette, ToggleChanges,
    ToggleSidebar, ShowHarnesses, CloseModal, NextTask, PreviousTask, NextWaiting, Submit, Quit,
]);

pub fn bind_keys(cx: &mut App) {
    let ws = Some("Workspace");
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
        KeyBinding::new("ctrl-shift-down", NextTask, ws),
        KeyBinding::new("ctrl-shift-up", PreviousTask, ws),
        KeyBinding::new("ctrl-shift-j", NextWaiting, ws),
        KeyBinding::new("ctrl-shift-q", Quit, ws),
        KeyBinding::new("escape", CloseModal, Some("Modal")),
        KeyBinding::new("ctrl-enter", Submit, Some("Modal")),
        KeyBinding::new("ctrl-enter", Submit, Some("Modal > Input")),
    ]);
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Divider {
    Sidebar,
    Changes,
}

pub struct Tab {
    pub view: Entity<TerminalView>,
    pub agent: bool,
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
}

#[derive(Clone)]
pub struct Toast {
    pub text: SharedString,
    pub error: bool,
}

pub struct Workspace {
    pub focus: FocusHandle,
    pub modal_focus: FocusHandle,
    pub paths: Paths,
    pub store: Store,
    pub harnesses: Vec<Harness>,
    /// `None` enquanto o PATH do shell ainda está sendo lido.
    pub installed: Option<HashMap<String, PathBuf>>,
    pub projects: Vec<Project>,
    pub tasks: Vec<Task>,
    pub terminals: HashMap<i64, Terminals>,
    pub totals: HashMap<i64, (usize, usize)>,
    pub active: Option<i64>,
    pub page: Page,
    pub modal: Option<Modal>,
    pub forms: Vec<HarnessForm>,
    pub toast: Option<Toast>,
    pub sidebar_open: bool,
    pub changes_open: bool,
    pub changes: Changes,
    pub diff_scroll: UniformListScrollHandle,
    pub sidebar_width: f32,
    pub changes_width: f32,
    pub dragging: Option<Divider>,
    /// Fechar um agente no meio do trabalho exige um segundo pedido.
    close_armed: Option<(i64, Instant)>,
    toast_job: Option<Job<()>>,
    changes_job: Option<Job<()>>,
    _poll: Job<()>,
}

impl Workspace {
    pub fn new(paths: Paths, window: &mut Window, cx: &mut Context<Self>) -> Result<Self> {
        let store = Store::open(&paths.data.join("enxame.db"))?;
        let (harnesses, warning) = match harness::load(&paths.config.join("harnesses.json")) {
            Ok(h) => (h, None),
            Err(e) => (harness::builtin(), Some(format!("Usando os agentes padrão: {e:#}"))),
        };
        let projects = store.projects()?;
        let tasks = store.tasks()?;
        let active = tasks.last().map(|t| t.id);

        let poll = cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(2500)).await;
            let alive = this.update_in(cx, |this, window, cx| {
                if window.is_window_active() && this.changes_open && this.page == Page::Task {
                    this.refresh_changes(cx);
                }
            });
            if alive.is_err() {
                break;
            }
        });

        let mut this = Self {
            focus: cx.focus_handle(),
            modal_focus: cx.focus_handle(),
            paths,
            store,
            harnesses,
            installed: None,
            projects,
            tasks,
            terminals: HashMap::new(),
            totals: HashMap::new(),
            active,
            page: Page::Task,
            modal: None,
            forms: vec![],
            toast: None,
            sidebar_open: true,
            changes_open: false,
            changes: Changes::default(),
            diff_scroll: UniformListScrollHandle::new(),
            sidebar_width: 272.,
            changes_width: 480.,
            dragging: None,
            close_armed: None,
            toast_job: None,
            changes_job: None,
            _poll: poll,
        };
        this.detect(cx);
        this.load_totals(cx);
        if let Some(w) = warning {
            this.say(w, true, cx);
        }
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.may_quit(window, cx)).unwrap_or(true)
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
        self.harnesses.iter().find(|h| h.id == id).cloned().unwrap_or_else(|| Harness {
            id: id.into(),
            name: id.into(),
            command: id.into(),
            ..Default::default()
        })
    }

    pub fn is_installed(&self, id: &str) -> bool {
        self.installed.as_ref().is_none_or(|m| m.contains_key(id))
    }

    pub fn status(&self, task: i64, cx: &App) -> Option<Status> {
        let tab = self.terminals.get(&task)?.tabs.iter().find(|t| t.agent)?;
        Some(tab.view.read(cx).status())
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        let t = self.terminals.get(&self.active?)?;
        t.tabs.get(t.active)
    }

    /// Ordem em que as tarefas aparecem na barra lateral.
    pub fn ordered_tasks(&self) -> Vec<i64> {
        self.projects
            .iter()
            .flat_map(|p| self.tasks.iter().filter(move |t| t.project_id == p.id).map(|t| t.id))
            .collect()
    }

    // ---- avisos ----

    pub fn say(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        self.toast = Some(Toast { text: text.into(), error });
        let time = Duration::from_secs(if error { 8 } else { 4 });
        self.toast_job = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            this.update(cx, |this, cx| {
                this.toast = None;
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
        cx.spawn(async move |this, cx| {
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
                this.installed = Some(found);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_terminal(
        &mut self,
        task: i64,
        launch: Launch,
        agent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !launch.cwd.is_dir() {
            anyhow::bail!("a pasta {} não existe mais", launch.cwd.display());
        }
        let mut result = Ok(());
        let mut made = None;
        // `cx.new` não devolve erro, então o processo nasce antes da entidade.
        match TerminalView::prepare(&launch) {
            Ok(parts) => made = Some(cx.new(|cx| TerminalView::new(parts, cx))),
            Err(e) => result = Err(e),
        }
        let Some(view) = made else { return result };
        let sub = cx.subscribe_in(&view, window, move |this, view, event, window, cx| {
            let TerminalEvent::StatusChanged(status) = event;
            this.on_status(task, view.entity_id(), *status, window, cx);
        });
        let set = self.terminals.entry(task).or_default();
        let label = if agent {
            "Agente".into()
        } else {
            set.shells += 1;
            format!("Terminal {}", set.shells).into()
        };
        let tab = Tab { view, agent, label, _sub: sub };
        if agent {
            set.tabs.retain(|t| !t.agent);
            set.tabs.insert(0, tab);
            set.active = 0;
        } else {
            set.tabs.push(tab);
            set.active = set.tabs.len() - 1;
        }
        self.focus_terminal(window, cx);
        cx.notify();
        Ok(())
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
        let launch = Launch {
            program: harness::expand_home(&h.command).to_string_lossy().into_owned(),
            args: h.arguments(start),
            cwd: task.dir,
            path_env: Some(harness::login_path().into()),
            unset_env: h.unset_env(),
        };
        if let Err(e) = self.open_terminal(id, launch, true, window, cx) {
            self.say(format!("{} não abriu: {e:#}", h.name), true, cx);
        }
    }

    pub fn open_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.active_task().cloned() else { return };
        self.page = Page::Task;
        let launch = Launch {
            program: harness::shell(),
            args: vec![],
            cwd: task.dir,
            path_env: None,
            unset_env: vec![],
        };
        if let Err(e) = self.open_terminal(task.id, launch, false, window, cx) {
            self.say(format!("O terminal não abriu: {e:#}"), true, cx);
        }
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
        if !set.tabs[index].agent {
            // Um shell encerrado com `exit` fecha a própria aba.
            if matches!(status, Status::Exited(_)) {
                self.remove_tab(task, index, window, cx);
            }
            return;
        }
        let watching = self.active == Some(task)
            && set.active == index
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
                    Status::Done => "O agente terminou.",
                    _ => "O agente está esperando uma resposta.",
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
        let handle = match (self.page, self.active_tab()) {
            (Page::Task, Some(tab)) => {
                tab.view.update(cx, |v, cx| v.mark_seen(cx));
                tab.view.read(cx).focus.clone()
            }
            _ => self.focus.clone(),
        };
        window.focus(&handle, cx);
    }

    pub fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(set) = self.active.and_then(|id| self.terminals.get_mut(&id)) {
            set.active = index.min(set.tabs.len().saturating_sub(1));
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
        let busy = tab.agent && tab.view.read(cx).status() == Status::Working;
        let armed = self
            .close_armed
            .take()
            .is_some_and(|(t, at)| t == id && at.elapsed() < Duration::from_secs(4));
        if busy && !armed {
            self.close_armed = Some((id, Instant::now()));
            self.say("O agente está trabalhando. Feche de novo para interromper.", false, cx);
            return;
        }
        self.remove_tab(id, index, window, cx);
    }

    fn remove_tab(&mut self, task: i64, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(set) = self.terminals.get_mut(&task) else { return };
        set.tabs.remove(index);
        if set.active > index || set.active >= set.tabs.len() {
            set.active = set.active.saturating_sub(1);
        }
        if set.tabs.is_empty() {
            self.terminals.remove(&task);
        }
        if self.active == Some(task) && self.modal.is_none() {
            self.focus_terminal(window, cx);
        }
        cx.notify();
    }

    // ---- tarefas ----

    pub fn select_task(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.active != Some(id) {
            self.active = Some(id);
            self.changes = Changes::default();
            self.changes_job = None;
            if self.changes_open {
                self.refresh_changes(cx);
            }
        }
        self.page = Page::Task;
        self.focus_terminal(window, cx);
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

    /// Pula para a próxima tarefa que espera a pessoa.
    pub fn next_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.ordered_tasks();
        let at = order.iter().position(|t| Some(*t) == self.active).map_or(0, |i| i + 1);
        let next = (0..order.len()).map(|i| order[(at + i) % order.len()]).find(|id| {
            matches!(self.status(*id, cx), Some(Status::NeedsReply | Status::Done))
        });
        match next {
            Some(id) => self.select_task(id, window, cx),
            None => self.say("Nenhum agente está esperando você.", false, cx),
        }
    }

    pub fn create_task(
        &mut self,
        project_id: i64,
        harness_id: String,
        prompt: String,
        name: String,
        worktree: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(project_id).cloned() else { return };
        let title = task_title(&name, &prompt, &self.harness(&harness_id).name);
        let parent = self.paths.data.join("worktrees").join(format!(
            "{}-{}",
            git::slug(&project.name),
            project.id
        ));
        let title2 = title.clone();
        let work = cx.background_spawn(async move {
            let made = if worktree {
                Some(git::create_worktree(&project.path, &parent, &title2)?)
            } else {
                None
            };
            anyhow::Ok((project.path, made))
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = work.await;
            this.update_in(cx, |this, window, cx| {
                let saved = made.and_then(|(path, tree)| {
                    let mut task = Task {
                        id: 0,
                        project_id,
                        title,
                        harness: harness_id,
                        dir: tree.as_ref().map_or(path, |t| t.path.clone()),
                        branch: tree.as_ref().map(|t| t.branch.clone()),
                        base_commit: tree.map(|t| t.base_commit),
                    };
                    this.store.add_task(&mut task)?;
                    Ok(task)
                });
                match saved {
                    Ok(task) => {
                        let id = task.id;
                        this.tasks.push(task);
                        this.modal = None;
                        this.select_task(id, window, cx);
                        this.start_agent(id, Start::New { prompt: &prompt }, window, cx);
                    }
                    Err(e) => match &mut this.modal {
                        Some(Modal::NewTask(form)) => {
                            form.busy = false;
                            form.error = Some(format!("Não consegui criar: {e:#}").into());
                        }
                        _ => this.say(format!("Não consegui criar a tarefa: {e:#}"), true, cx),
                    },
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
        let Some(task) = self.task(id).cloned() else { return };
        let Some(project) = self.project(task.project_id).cloned() else { return };
        self.terminals.remove(&id);
        let (dir, isolated) = (task.dir.clone(), task.branch.is_some());
        let work = cx.background_spawn(async move {
            if !isolated {
                return Ok(());
            }
            git::remove_worktree(&project.path, &dir, force)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                match result.and_then(|_| this.store.remove_task(id)) {
                    Ok(()) => {
                        this.tasks.retain(|t| t.id != id);
                        this.totals.remove(&id);
                        this.modal = None;
                        if this.active == Some(id) {
                            this.active = None;
                            this.changes = Changes::default();
                            if let Some(next) = this.ordered_tasks().last().copied() {
                                this.select_task(next, window, cx);
                            } else {
                                this.focus_terminal(window, cx);
                            }
                        }
                        if let Some(branch) = task.branch {
                            this.say(format!("Tarefa removida. Os commits continuam em {branch}."), false, cx);
                        }
                    }
                    Err(e) => {
                        this.modal = None;
                        this.say(format!("Não removi a tarefa: {e:#}"), true, cx);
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
            self.say("Remova antes as tarefas deste projeto.", false, cx);
            return;
        }
        match self.store.remove_project(id) {
            Ok(()) => self.projects.retain(|p| p.id != id),
            Err(e) => self.say(format!("Não removi o projeto: {e:#}"), true, cx),
        }
        cx.notify();
    }

    // ---- alterações ----

    pub fn toggle_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changes_open = !self.changes_open;
        if self.changes_open {
            self.page = Page::Task;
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

    fn refresh_totals(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(task) = self.task(id).cloned() else { return };
        let work = cx.background_spawn(async move { read_changes(&task) });
        cx.spawn(async move |this, cx| {
            if let Ok(files) = work.await {
                this.update(cx, |this, cx| {
                    this.totals.insert(id, sum(&files));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        if self.changes_job.is_some() {
            return;
        }
        let Some(task) = self.active_task().cloned() else { return };
        let id = task.id;
        let selected = self.changes.selected.clone();
        let work = cx.background_spawn(async move {
            let files = read_changes(&task)?;
            let file = files
                .iter()
                .find(|f| Some(&f.path) == selected.as_ref())
                .or(files.first())
                .cloned();
            let lines = match &file {
                Some(f) => git::file_diff(&task.dir, &base_of(&task), f)?,
                None => vec![],
            };
            anyhow::Ok((files, file.map(|f| f.path), lines))
        });
        self.changes_job = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.changes_job = None;
                if this.active != Some(id) {
                    return;
                }
                match result {
                    Ok((files, selected, lines)) => {
                        this.totals.insert(id, sum(&files));
                        let same = this.changes.selected == selected
                            && *this.changes.lines == lines
                            && matches!(&this.changes.files, Some(Ok(f)) if *f == files);
                        if same {
                            return;
                        }
                        this.changes.files = Some(Ok(files));
                        this.changes.selected = selected;
                        this.changes.lines = lines.into();
                    }
                    Err(e) => {
                        this.changes =
                            Changes { files: Some(Err(format!("{e:#}").into())), ..Default::default() }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn select_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.changes.selected = Some(path);
        self.diff_scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        self.changes_job = None;
        self.refresh_changes(cx);
        cx.notify();
    }

    // ---- sair ----

    fn may_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let working =
            self.tasks.iter().filter(|t| self.status(t.id, cx) == Some(Status::Working)).count();
        if working == 0 {
            return true;
        }
        self.open_modal(Modal::ConfirmQuit { working }, window, cx);
        false
    }

    pub fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_quit(window, cx) {
            self.shutdown(cx);
        }
    }

    pub fn shutdown(&mut self, cx: &mut Context<Self>) {
        self.terminals.clear();
        cx.defer(|cx| cx.quit());
    }
}

/// Compara com o ponto de partida do worktree; sem worktree, com o último commit.
fn base_of(task: &Task) -> String {
    task.base_commit.clone().unwrap_or_else(|| "HEAD".into())
}

fn read_changes(task: &Task) -> Result<Vec<FileChange>> {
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

fn task_title(name: &str, prompt: &str, harness: &str) -> String {
    let name = name.trim();
    if !name.is_empty() {
        return name.chars().take(80).collect();
    }
    let first = prompt.trim().lines().next().unwrap_or("").trim();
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
        assert_eq!(task_title("", "corrigir o botão\nmais", "Codex"), "corrigir o botão");
        let long = task_title("", "adicionar testes de integração para o módulo de pagamentos", "C");
        assert!(long.ends_with('…') && long.chars().count() <= 46, "{long}");
    }
}
