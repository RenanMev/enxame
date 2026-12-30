//! Comandos do projeto: a lista do Ctrl Shift M e as abas em que eles rodam.

use std::collections::{HashMap, HashSet};

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, EntityId, FontWeight, ScrollHandle,
    SharedString, Subscription, Window,
};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    switch::Switch,
    IconName,
};
use gpui_kit_assets::IconName as Lucide;

use super::{modals::Modal, theme::*, widgets::*, workspace::*};
use crate::{
    commands::{
        self,
        proof::{standing, Standing},
        Command, Suggestion,
    },
    git, harness,
    store::Task,
    term::{Launch, Status, TerminalView},
};

#[derive(Default)]
pub struct Comandos {
    /// Que comando roda em cada aba. A aba fica depois que ele termina.
    tabs: HashMap<EntityId, i64>,
    /// Verificações que ainda rodam, pela aba.
    proofs: HashMap<EntityId, LiveProof>,
    /// Terminal e comando de uma verificação pedida, enquanto o código é lido: um segundo
    /// clique não abre outra.
    starting: HashSet<(i64, i64)>,
}

struct LiveProof {
    run: i64,
    /// O terminal de origem, que pode já não ser o que está à frente.
    task: Task,
}

impl Comandos {
    pub fn is_command(&self, view: EntityId) -> bool {
        self.tabs.contains_key(&view)
    }
}

pub struct Panel {
    project: i64,
    saved: Vec<Command>,
    /// `None` enquanto lê os arquivos do projeto.
    suggestions: Option<Vec<Suggestion>>,
    query: Entity<InputState>,
    index: usize,
    scroll: ScrollHandle,
    screen: Screen,
    _sub: Subscription,
}

enum Screen {
    List,
    Form(Form),
    /// Este comando ainda está rodando.
    Restart(i64),
    Delete(i64),
}

struct Form {
    edit: Option<i64>,
    name: Entity<InputState>,
    line: Entity<InputState>,
    verify: bool,
    error: Option<SharedString>,
    _subs: [Subscription; 2],
}

#[derive(Clone, Copy)]
enum Row {
    Saved(usize),
    Suggested(usize),
}

impl Panel {
    /// O que a busca deixa à mostra: os salvos e, depois, as sugestões ainda não salvas.
    fn rows(&self, query: &str) -> Vec<Row> {
        let hit = |name: &str, line: &str| crate::text::matches(query, &format!("{name} {line}"));
        let saved = self
            .saved
            .iter()
            .enumerate()
            .filter(|(_, c)| hit(&c.name, &c.line))
            .map(|(i, _)| Row::Saved(i));
        let suggested = self
            .suggestions
            .iter()
            .flatten()
            .enumerate()
            .filter(|(_, s)| !self.saved.iter().any(|c| c.line == s.line))
            .filter(|(_, s)| hit(&s.name, &s.line))
            .map(|(i, _)| Row::Suggested(i));
        saved.chain(suggested).collect()
    }
}

fn running(view: &Entity<TerminalView>, cx: &gpui::App) -> bool {
    !matches!(view.read(cx).status(), Status::Exited(_))
}

impl Workspace {
    pub fn open_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.modal, Some(Modal::Comandos(_))) {
            self.close_modal(window, cx);
            return;
        }
        let Some(task) = self.active_task().cloned() else {
            self.say("Abra um terminal primeiro: o comando roda na pasta dele.", false, cx);
            return;
        };
        let saved = match self.store.commands(task.project_id) {
            Ok(saved) => saved,
            Err(e) => return self.say(format!("Não li os comandos: {e:#}"), true, cx),
        };
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Rodar um comando"));
        let sub =
            cx.subscribe_in(
                &query,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        if let Some(Modal::Comandos(p)) = &mut this.modal {
                            p.index = 0;
                            p.scroll.scroll_to_item(0);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.choose_command(None, window, cx),
                    _ => {}
                },
            );
        let panel = Panel {
            project: task.project_id,
            saved,
            suggestions: None,
            query: query.clone(),
            index: 0,
            scroll: ScrollHandle::new(),
            screen: Screen::List,
            _sub: sub,
        };
        self.open_modal(Modal::Comandos(panel), window, cx);
        query.update(cx, |q, cx| q.focus(window, cx));
        let (dir, id) = (task.dir, query.entity_id());
        let work = cx.background_spawn(async move { commands::suggest(&dir) });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            this.update(cx, |this, cx| {
                if let Some(Modal::Comandos(p)) = &mut this.modal {
                    // A janela pode ter sido fechada e aberta em outro projeto.
                    if p.query.entity_id() == id {
                        p.suggestions = Some(found);
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// ↑ e ↓ na lista de comandos.
    pub fn move_commands(&mut self, step: isize, cx: &mut Context<Self>) -> bool {
        let Some(Modal::Comandos(p)) = &mut self.modal else { return false };
        if !matches!(p.screen, Screen::List) {
            return false;
        }
        let n = p.rows(&p.query.read(cx).value()).len() as isize;
        if n > 0 {
            p.index = (p.index as isize + step).rem_euclid(n) as usize;
            p.scroll.scroll_to_item(p.index);
        }
        cx.notify();
        true
    }

    fn choose_command(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Modal::Comandos(p)) = &self.modal else { return };
        let rows = p.rows(&p.query.read(cx).value());
        match rows.get(index.unwrap_or(p.index)) {
            Some(Row::Saved(i)) => {
                let id = p.saved[*i].id;
                self.run_command_tab(id, false, window, cx);
            }
            // Uma sugestão vem de um arquivo do repositório: mostra o comando antes.
            Some(Row::Suggested(i)) => {
                let Some(s) = p.suggestions.as_ref().map(|s| s[*i].clone()) else { return };
                self.edit_command(None, &s.name, &s.line, s.looks_like_test(), window, cx);
            }
            None => {}
        }
    }

    fn edit_command(
        &mut self,
        edit: Option<i64>,
        name: &str,
        line: &str,
        verify: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut field = |value: &str, hint: &'static str, cx: &mut Context<Self>| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            let value = value.to_string();
            input.update(cx, |i, cx| i.set_value(value, window, cx));
            let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_command_form(true, window, cx);
                }
            });
            (input, sub)
        };
        let (name_input, a) = field(name, "Rodar", cx);
        let (line_input, b) = field(line, "npm run dev", cx);
        let first = if name.is_empty() { name_input.clone() } else { line_input.clone() };
        if let Some(Modal::Comandos(p)) = &mut self.modal {
            p.screen = Screen::Form(Form {
                edit,
                name: name_input,
                line: line_input,
                verify,
                error: None,
                _subs: [a, b],
            });
        }
        first.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    fn save_command_form(&mut self, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Comandos(p)) = &mut self.modal else { return };
        let Screen::Form(form) = &mut p.screen else { return };
        let name = form.name.read(cx).value().trim().to_string();
        let line = form.line.read(cx).value().trim().to_string();
        if name.is_empty() || line.is_empty() {
            form.error = Some("Dê um nome e escreva o comando.".into());
            cx.notify();
            return;
        }
        let saved = self.store.save_command(p.project, form.edit, &name, &line, form.verify);
        let id = match saved.and_then(|id| Ok((id, self.store.commands(p.project)?))) {
            Ok((id, list)) => {
                p.saved = list;
                id
            }
            Err(e) => {
                form.error = Some(format!("Não consegui salvar: {e:#}").into());
                cx.notify();
                return;
            }
        };
        if self.changes_open {
            self.refresh_changes(cx);
        }
        if run {
            self.run_command_tab(id, false, window, cx);
        } else {
            self.show_command_list(window, cx);
        }
    }

    fn show_command_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Modal::Comandos(p)) = &mut self.modal {
            p.screen = Screen::List;
            p.index = 0;
            let query = p.query.clone();
            query.update(cx, |q, cx| q.focus(window, cx));
        }
        cx.notify();
    }

    fn ask_on_screen(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Modal::Comandos(p)) = &mut self.modal {
            p.screen = screen;
            window.focus(&self.modal_focus, cx);
        }
        cx.notify();
    }

    fn delete_command(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Comandos(p)) = &mut self.modal else { return };
        let project = p.project;
        match self.store.remove_command(id).and_then(|_| self.store.commands(project)) {
            Ok(list) => {
                p.saved = list;
                // O banco pode dar o mesmo número ao próximo comando.
                self.commands.tabs.values_mut().filter(|c| **c == id).for_each(|c| *c = 0);
            }
            Err(e) => self.say(format!("Não apaguei o comando: {e:#}"), true, cx),
        }
        self.show_command_list(window, cx);
    }

    /// Enter numa pergunta: sempre a resposta que não perde nada.
    pub fn confirm_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Comandos(p)) = &self.modal else { return };
        match p.screen {
            Screen::Restart(id) => self.show_command_tab(id, window, cx),
            Screen::Delete(_) => self.show_command_list(window, cx),
            _ => {}
        }
    }

    /// A aba da tarefa ativa em que este comando roda ou rodou.
    fn command_tab(&self, command: i64) -> Option<(usize, Entity<TerminalView>)> {
        self.command_tab_of(self.active?, command)
    }

    fn command_tab_of(&self, task: i64, command: i64) -> Option<(usize, Entity<TerminalView>)> {
        let set = self.terminals.get(&task)?;
        set.tabs
            .iter()
            .enumerate()
            .find(|(_, t)| self.commands.tabs.get(&t.view.entity_id()) == Some(&command))
            .map(|(i, t)| (i, t.view.clone()))
    }

    pub fn running_commands(&self, task: i64, cx: &gpui::App) -> usize {
        let tabs = self.terminals.get(&task).into_iter().flat_map(|s| &s.tabs);
        tabs.filter(|t| self.commands.is_command(t.view.entity_id()) && running(&t.view, cx))
            .count()
    }

    fn show_command_tab(&mut self, command: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        self.page = Page::Task;
        match self.command_tab(command) {
            Some((index, _)) => self.select_tab(index, window, cx),
            None => self.focus_terminal(window, cx),
        }
        cx.notify();
    }

    /// Roda na pasta da tarefa ativa. Reaproveita a aba do mesmo comando; se ele ainda
    /// está rodando, só reinicia com `restart`.
    pub fn run_command_tab(
        &mut self,
        id: i64,
        restart: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.active_task().cloned() else { return };
        let command = match self.store.command(id) {
            Ok(Some(c)) => c,
            Ok(None) => return self.say("Esse comando foi apagado.", false, cx),
            Err(e) => return self.say(format!("Não li o comando: {e:#}"), true, cx),
        };
        if self.commands.starting.contains(&(task.id, id)) {
            return;
        }
        if !restart && self.command_tab(id).is_some_and(|(_, v)| running(&v, cx)) {
            if !matches!(self.modal, Some(Modal::Comandos(_))) {
                self.open_commands(window, cx);
            }
            self.ask_on_screen(Screen::Restart(id), window, cx);
            return;
        }
        self.modal = None;
        self.page = Page::Task;
        if !command.verify {
            self.open_command(task, command, None, window, cx);
            return;
        }
        // O código é lido antes de o comando começar, para o resultado dizer o que examinou.
        self.commands.starting.insert((task.id, id));
        let origin = task.clone();
        let work = cx.background_spawn(async move {
            git::repo_root(&origin.dir).map(|_| read_version(&origin).ok())
        });
        cx.spawn_in(window, async move |this, cx| {
            let seen = work.await;
            this.update_in(cx, |this, window, cx| {
                this.commands.starting.remove(&(task.id, id));
                // Enquanto isso o terminal ou o comando pode ter saído da lista.
                if this.task(task.id).is_some() && matches!(this.store.command(id), Ok(Some(_))) {
                    this.open_command(task, command, seen, window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// `seen` é o código que o comando vai examinar, `Some(None)` se não deu para ler. Sem
    /// `seen`, roda sem deixar prova.
    fn open_command(
        &mut self,
        task: Task,
        command: Command,
        seen: Option<Option<git::Version>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = command.id;
        let old = self.command_tab_of(task.id, id);
        let start = |v: Option<git::Version>| {
            self.store.start_proof(task.id, &command, &task.dir, v.as_ref())
        };
        let run = match seen.map(start).transpose() {
            Ok(run) => run,
            Err(e) => return self.say(format!("Não registrei a verificação: {e:#}"), true, cx),
        };
        // Interativo e de login, para achar node, cargo e o que mais o shell configura.
        let launch = Launch {
            program: harness::shell(),
            args: vec!["-ilc".into(), command.line],
            cwd: task.dir.clone(),
            path_env: Some(harness::login_path().into()),
            env: vec![],
            unset_env: vec![],
        };
        if let Err(e) = self.open_terminal(task.id, launch, Role::Command(command.name), window, cx)
        {
            if let Some(run) = run {
                self.interrupt_proof(run, cx);
            }
            self.say(format!("O comando não abriu: {e:#}"), true, cx);
            return;
        }
        let Some(set) = self.terminals.get_mut(&task.id) else { return };
        let Some(new) = set.tabs.last().map(|t| t.view.entity_id()) else { return };
        self.commands.tabs.insert(new, id);
        // A aba nova toma o lugar da antiga.
        if let Some((at, view)) = old {
            if let Some(tab) = set.tabs.pop() {
                self.commands.tabs.remove(&view.entity_id());
                set.tabs[at] = tab;
                set.active = at;
                self.panels.replace_tab(view.entity_id(), new);
            }
        }
        let front = self.active == Some(task.id) && self.page == Page::Task;
        if let Some(run) = run {
            self.commands.proofs.insert(new, LiveProof { run, task });
        }
        self.drop_proofs();
        if front {
            self.focus_terminal(window, cx);
        }
        cx.notify();
    }

    /// O processo de uma aba saiu. O resultado só vale para o código que está lá agora, e
    /// só se for o mesmo do começo.
    pub fn command_ended(
        &mut self,
        view: &Entity<TerminalView>,
        code: i32,
        cx: &mut Context<Self>,
    ) {
        let Some(LiveProof { run, task }) = self.commands.proofs.remove(&view.entity_id()) else {
            return;
        };
        if view.read(cx).cancelled(code) {
            self.interrupt_proof(run, cx);
            cx.notify();
            return;
        }
        let id = task.id;
        let work = cx.background_spawn(async move { read_version(&task).ok() });
        cx.spawn(async move |this, cx| {
            let now = work.await;
            this.update(cx, |this, cx| {
                if let Err(e) = this.store.finish_proof(run, code, now.as_ref()) {
                    this.say(format!("Não gravei o resultado: {e:#}"), true, cx);
                }
                if this.active == Some(id) && this.changes_open {
                    this.refresh_changes(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn interrupt_proof(&mut self, run: i64, cx: &mut Context<Self>) {
        if let Err(e) = self.store.interrupt_proof(run) {
            self.say(format!("Não gravei a interrupção: {e:#}"), true, cx);
        }
    }

    /// Interrompe as verificações cuja aba já não existe.
    pub fn drop_proofs(&mut self) {
        let open: HashSet<EntityId> =
            self.terminals.values().flat_map(|s| &s.tabs).map(|t| t.view.entity_id()).collect();
        let store = &self.store;
        self.commands.proofs.retain(|view, live| {
            let alive = open.contains(view);
            if !alive {
                if let Err(e) = store.interrupt_proof(live.run) {
                    eprintln!("enxame: não gravei a interrupção: {e:#}");
                }
            }
            alive
        });
    }

    pub fn has_checks(&self, project: i64) -> bool {
        self.store.commands(project).is_ok_and(|all| all.iter().any(|c| c.verify))
    }

    /// Cada verificação do projeto e quanto ela vale para o código do terminal à frente.
    fn checks(&self) -> anyhow::Result<Vec<(Command, Standing)>> {
        let Some(task) = self.active_task() else { return Ok(vec![]) };
        let mut out = vec![];
        for command in self.store.commands(task.project_id)?.into_iter().filter(|c| c.verify) {
            let state = if self.commands.starting.contains(&(task.id, command.id)) {
                Standing::Running
            } else {
                let proof = self.store.proof(task.id, command.id)?;
                standing(proof.as_ref(), &command, &task.dir, &self.changes.version)
            };
            out.push((command, state));
        }
        Ok(out)
    }

    /// Acima do diff: o que já foi verificado neste código. Uma linha por comando, para um
    /// resultado bom não esconder um ruim.
    pub fn render_checks(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Sem git, ou sem a pasta, não há código a que ligar um resultado.
        if matches!(self.changes.files, Some(Err(_))) {
            return None;
        }
        self.active_task()?;
        let row = || {
            div()
                .flex_none()
                .min_h(px(32.))
                .pl(px(18.))
                .pr(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.5))
        };
        let note =
            |text: String| div().flex_1().min_w_0().truncate().text_color(faint()).child(text);
        let rows: Vec<AnyElement> = match self.checks() {
            Err(e) => {
                vec![row().child(note(format!("Não li as verificações: {e:#}"))).into_any_element()]
            }
            Ok(all) if all.is_empty() => vec![row()
                .child(note("Nenhum comando verifica este código.".into()))
                .child(
                    quiet(
                        "escolher-verificacao",
                        "Escolher",
                        cx.listener(|this, _, window, cx| this.open_commands(window, cx)),
                    )
                    .debug_selector(|| "escolher-verificacao".into()),
                )
                .into_any_element()],
            Ok(all) => all
                .into_iter()
                .map(|(command, state)| {
                    let (id, running) = (command.id, state == Standing::Running);
                    let (color, filled, said) = check_mark(state);
                    let key = format!("verificar-{id}");
                    row()
                        .child(dot(DOT, color, filled))
                        .child(div().min_w_0().truncate().child(command.name))
                        .child(
                            div()
                                .id(SharedString::from(format!("estado-{id}")))
                                .debug_selector(|| format!("estado-{id}-{}", said.0))
                                .flex_none()
                                .text_color(color)
                                .tooltip(tip(said.1))
                                .child(match state {
                                    Standing::Failed(code) => format!("falhou, código {code}"),
                                    _ => said.0.to_string(),
                                }),
                        )
                        .child(div().flex_1())
                        .child(
                            quiet(
                                SharedString::from(key.clone()),
                                if running { "Ver a aba" } else { "Rodar" },
                                cx.listener(move |this, _, window, cx| {
                                    if running {
                                        this.show_command_tab(id, window, cx)
                                    } else {
                                        this.run_command_tab(id, false, window, cx)
                                    }
                                }),
                            )
                            .debug_selector(|| key),
                        )
                        .into_any_element()
                })
                .collect(),
        };
        Some(
            div()
                .id("verificacoes")
                .flex_none()
                .max_h(px(136.))
                .overflow_y_scroll()
                .border_b_1()
                .border_color(line())
                .pb(px(4.))
                .flex()
                .flex_col()
                .children(rows)
                .into_any_element(),
        )
    }

    /// Na aba: rodando, deu certo ou falhou.
    pub fn render_command_mark(
        &self,
        view: &Entity<TerminalView>,
        cx: &gpui::App,
    ) -> Option<AnyElement> {
        if !self.commands.is_command(view.entity_id()) {
            return None;
        }
        let (color, filled, said) = match view.read(cx).status() {
            Status::Exited(0) => (green(), true, "terminou bem".into()),
            Status::Exited(code) => (coral(), true, format!("falhou com código {code}")),
            _ => (muted(), false, "rodando".into()),
        };
        Some(tab_mark(color, filled, said))
    }

    /// Embaixo do terminal de um comando que terminou.
    pub fn render_command_bar(&self, tab: &Tab, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = tab.view.clone();
        let id = *self.commands.tabs.get(&view.entity_id())?;
        let Status::Exited(code) = view.read(cx).status() else { return None };
        let command = self.store.command(id).ok().flatten();
        let name = tab.label.clone();
        let text = if code == 0 {
            format!("“{name}” terminou bem.")
        } else {
            format!("“{name}” falhou com código {code}.")
        };
        Some(
            div()
                .flex_none()
                .px(px(16.))
                .py(px(10.))
                .border_t_1()
                .border_color(line())
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(13.))
                .child(dot(DOT, if code == 0 { green() } else { coral() }, true))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .children(command.map(|_| {
                    secondary(
                        "rodar-de-novo",
                        "Rodar de novo",
                        cx.listener(move |this, _, window, cx| {
                            this.run_command_tab(id, false, window, cx)
                        }),
                    )
                }))
                .into_any_element(),
        )
    }

    pub fn render_commands(&self, p: &Panel, cx: &mut Context<Self>) -> AnyElement {
        match &p.screen {
            Screen::List => self.render_command_list(p, cx),
            Screen::Form(form) => self.render_command_form(form, cx),
            Screen::Restart(id) => {
                let id = *id;
                let name = name_of(p, id);
                question(
                    format!("“{name}” ainda está rodando"),
                    "Reiniciar interrompe o que está na aba e roda de novo.",
                    quiet(
                        "ver-aba",
                        "Ver a aba",
                        cx.listener(move |this, _, window, cx| {
                            this.show_command_tab(id, window, cx)
                        }),
                    ),
                    danger(
                        "reiniciar",
                        "Reiniciar",
                        cx.listener(move |this, _, window, cx| {
                            this.run_command_tab(id, true, window, cx)
                        }),
                    ),
                )
            }
            Screen::Delete(id) => {
                let id = *id;
                let name = name_of(p, id);
                question(
                    format!("Apagar o comando “{name}”?"),
                    "Ele sai da lista deste projeto. Uma aba que já esteja rodando continua.",
                    quiet(
                        "voltar",
                        "Cancelar",
                        cx.listener(|this, _, window, cx| this.show_command_list(window, cx)),
                    ),
                    danger(
                        "apagar",
                        "Apagar comando",
                        cx.listener(move |this, _, window, cx| this.delete_command(id, window, cx)),
                    ),
                )
            }
        }
    }

    fn render_command_list(&self, p: &Panel, cx: &mut Context<Self>) -> AnyElement {
        let query = p.query.read(cx).value().to_string();
        let rows = p.rows(&query);
        let project = self.project(p.project).map(|p| p.name.clone()).unwrap_or_default();
        let mut group = None;
        let items: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let on = i == p.index;
                let (name, line, detail, id, verify) = match row {
                    Row::Saved(at) => {
                        let c = &p.saved[*at];
                        (c.name.clone(), c.line.clone(), String::new(), Some(c.id), c.verify)
                    }
                    Row::Suggested(at) => {
                        let s = &p.suggestions.as_deref().unwrap_or_default()[*at];
                        (s.name.clone(), s.line.clone(), s.detail.clone(), None, false)
                    }
                };
                let saved = id.is_some();
                let label = (group.replace(saved) != Some(saved)).then(|| {
                    if saved {
                        format!("Comandos de {project}")
                    } else {
                        "Sugestões dos arquivos do projeto".into()
                    }
                });
                let busy =
                    id.and_then(|id| self.command_tab(id)).is_some_and(|(_, v)| running(&v, cx));
                let group_name = SharedString::from(format!("comando-{i}"));
                let small =
                    |b: gpui::Stateful<gpui::Div>| b.size(px(24.)).tab_index(0).focus_visible(ring);
                let item = div()
                    .id(("comando", i))
                    .group(group_name.clone())
                    .min_h(px(44.))
                    .mx(px(6.))
                    .px(px(12.))
                    .py(px(5.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(selected()))
                    .when(!on, |d| d.hover(|s| s.bg(hover())))
                    .child(
                        gpui_component::Icon::new(if saved { Lucide::Play } else { Lucide::Plus })
                            .size(px(14.))
                            .text_color(faint()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(13.5)).child(name.clone()))
                            .child(
                                div()
                                    .truncate()
                                    .font_family(MONO)
                                    .text_size(px(11.5))
                                    .text_color(muted())
                                    .child(line.clone()),
                            )
                            .when(!detail.is_empty() && on, |d| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .text_color(faint())
                                        .child(detail.clone()),
                                )
                            }),
                    )
                    .when(busy, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(muted())
                                .child("rodando"),
                        )
                    })
                    .children(id.map(|id| {
                        let (name, line) = (name.clone(), line.clone());
                        div()
                            .flex_none()
                            .flex()
                            .when(!on, |d| d.opacity(0.).group_hover(group_name, |s| s.opacity(1.)))
                            .child(small(icon_button(
                                ("editar-comando", i),
                                Lucide::Pencil,
                                "Editar",
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.edit_command(Some(id), &name, &line, verify, window, cx)
                                }),
                            )))
                            .child(small(icon_button(
                                ("apagar-comando", i),
                                Lucide::Trash,
                                "Apagar",
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.ask_on_screen(Screen::Delete(id), window, cx)
                                }),
                            )))
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_command(Some(i), window, cx)
                    }));
                div()
                    .flex_none()
                    .children(label.map(|l| {
                        div()
                            .h(px(28.))
                            .px(px(18.))
                            .flex()
                            .items_center()
                            .text_size(px(12.))
                            .text_color(faint())
                            .child(l)
                    }))
                    .child(item)
            })
            .collect();
        let empty = if !rows.is_empty() {
            None
        } else if p.suggestions.is_none() {
            Some("Procurando sugestões…")
        } else if !query.trim().is_empty() {
            Some("Nenhum comando com esse nome.")
        } else {
            Some("Nenhum comando ainda. Crie um, como “Rodar” ou “Testar”.")
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(8.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(line())
                    .child(Input::new(&p.query).appearance(false)),
            )
            .child(
                div()
                    .id("lista-de-comandos")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .track_scroll(&p.scroll)
                    .py(px(6.))
                    .flex()
                    .flex_col()
                    .children(items)
                    .children(empty.map(|t| {
                        div().px(px(18.)).py(px(10.)).text_size(px(13.)).text_color(muted()).child(t)
                    })),
            )
            .child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(line())
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(faint())
                            .child("Enter roda na pasta do terminal atual. Nada roda sem você escolher."),
                    )
                    .child(secondary(
                        "novo-comando",
                        "Novo comando",
                        cx.listener(|this, _, window, cx| this.edit_command(None, "", "", false, window, cx)),
                    )),
            )
            .into_any_element()
    }

    fn render_command_form(&self, form: &Form, cx: &mut Context<Self>) -> AnyElement {
        let field = |label: &'static str, input: &Entity<InputState>| {
            div().flex().flex_col().gap(px(6.)).child(field_label(label)).child(Input::new(input))
        };
        div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div().flex_1().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(
                            if form.edit.is_some() { "Editar comando" } else { "Novo comando" },
                        ),
                    )
                    .child(icon_button(
                        "voltar-a-lista",
                        IconName::Close,
                        "Voltar à lista",
                        cx.listener(|this, _, window, cx| this.show_command_list(window, cx)),
                    )),
            )
            .child(field("Nome", &form.name))
            .child(field("Comando", &form.line))
            .child(div().text_size(px(12.)).line_height(px(18.)).text_color(faint()).child(
                "Roda no seu shell, na pasta do terminal atual, só quando você pedir. O Preparo \
                 dos fluxos é outra coisa e roda sozinho em cada cópia.",
            ))
            .child(
                div()
                    .id("verifica-o-codigo")
                    .debug_selector(|| "verifica-o-codigo".into())
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_visible(ring)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(13.)).child("Verifica o código"))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(18.))
                                    .text_color(faint())
                                    .child(
                                        "O resultado aparece nas Alterações e só vale para o \
                                         código que o comando examinou.",
                                    ),
                            ),
                    )
                    // Só mostra o estado; quem recebe o clique é a linha.
                    .child(Switch::new("verifica-estado").checked(form.verify).tab_stop(false))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(Modal::Comandos(p)) = &mut this.modal {
                            if let Screen::Form(form) = &mut p.screen {
                                form.verify = !form.verify;
                                cx.notify();
                            }
                        }
                    })),
            )
            .children(
                form.error.clone().map(|e| div().text_size(px(13.)).text_color(coral()).child(e)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(quiet(
                        "so-salvar",
                        "Só salvar",
                        cx.listener(|this, _, window, cx| {
                            this.save_command_form(false, window, cx)
                        }),
                    ))
                    .child(primary(
                        "salvar-e-rodar",
                        "Salvar e rodar",
                        cx.listener(|this, _, window, cx| this.save_command_form(true, window, cx)),
                    )),
            )
            .into_any_element()
    }
}

/// Cor, preenchimento, palavra e explicação de um estado.
fn check_mark(state: Standing) -> (gpui::Hsla, bool, (&'static str, &'static str)) {
    match state {
        Standing::Missing => (muted(), false, ("ausente", "Ainda não rodou neste terminal")),
        Standing::Checking => (muted(), false, ("conferindo", "Lendo o código de agora")),
        Standing::Running => (muted(), false, ("rodando", "O resultado ainda não saiu")),
        Standing::Passed => (green(), true, ("passou", "Saiu com 0 neste mesmo código")),
        Standing::Failed(_) => (coral(), true, ("falhou", "Falhou neste mesmo código")),
        Standing::Interrupted => {
            (muted(), true, ("interrompido", "Parou antes de dar um resultado"))
        }
        Standing::Stale => {
            (muted(), true, ("desatualizado", "O código ou o comando mudou; rode de novo"))
        }
    }
}

fn name_of(p: &Panel, id: i64) -> String {
    p.saved.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default()
}

fn question(
    title: String,
    text: &'static str,
    back: gpui::Stateful<gpui::Div>,
    go: gpui::Stateful<gpui::Div>,
) -> AnyElement {
    div()
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(title))
        .child(div().text_size(px(13.)).line_height(px(20.)).text_color(muted()).child(text))
        .child(div().pt(px(4.)).flex().justify_end().gap(px(8.)).child(back).child(go))
        .into_any_element()
}

#[cfg(test)]
mod tests;
