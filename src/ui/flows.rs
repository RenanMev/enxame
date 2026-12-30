//! Editor de fluxos: o quadro, o painel da etapa e a lista de fluxos.

use std::path::{Path, PathBuf};

use gpui::{
    actions, div, prelude::*, px, AnyElement, App, Context, CursorStyle, Div, Entity, FocusHandle,
    FontWeight, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollDelta, ScrollEvent, SharedString, Subscription, Window,
};
use gpui_component::{
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    switch::Switch,
    Icon, IconName,
};
use gpui_kit_assets::IconName as Lucide;

use super::{
    board::{self, Board, Extra, Hit, Look},
    modals::Modal,
    motion,
    shell::still,
    theme::*,
    widgets::*,
    workspace::*,
};
use crate::{
    flow::model::{self, Exit, Flow, Kind, Problem, Step, StepId},
    store::SavedFlow,
};

actions!(overview, [RemoveStep, UndoFlow, RedoFlow, StepLeft, StepRight, StepUp, StepDown]);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("Board");
    cx.bind_keys([
        KeyBinding::new("delete", RemoveStep, ctx),
        KeyBinding::new("backspace", RemoveStep, ctx),
        KeyBinding::new("ctrl-z", UndoFlow, ctx),
        KeyBinding::new("ctrl-shift-z", RedoFlow, ctx),
        KeyBinding::new("ctrl-y", RedoFlow, ctx),
        KeyBinding::new("left", StepLeft, ctx),
        KeyBinding::new("right", StepRight, ctx),
        KeyBinding::new("up", StepUp, ctx),
        KeyBinding::new("down", StepDown, ctx),
    ]);
}

type P = (f32, f32);
const HISTORY: usize = 80;
const PANEL: f32 = 312.;
const KINDS: [Kind; 4] = [Kind::Agent, Kind::Command, Kind::Human, Kind::Join];

/// O que o mouse está arrastando num quadro.
#[derive(Clone, Debug)]
pub enum Drag {
    Pan(Point<Pixels>),
    Move { step: StepId, grab: P, moved: bool },
    Pull { from: StepId, exit: Exit, at: P, start: P },
}

#[derive(Clone, Copy)]
enum Origin {
    Exit(StepId, Exit),
    Link(StepId, Exit, StepId),
}

struct Menu {
    /// No sistema do fluxo, para acompanhar o quadro.
    at: P,
    origin: Origin,
    /// Onde a etapa nova nasce, quando a pessoa soltou a linha num lugar vazio.
    drop: Option<P>,
}

struct Fields {
    name: Entity<InputState>,
    text: Entity<TextareaState>,
    model: Entity<InputState>,
    skills: Entity<InputState>,
    _subs: Vec<Subscription>,
}

pub struct Editor {
    pub id: i64,
    pub flow: Flow,
    pub board: Board,
    selected: Option<StepId>,
    fields: Option<Fields>,
    title: Entity<InputState>,
    _title_sub: Subscription,
    menu: Option<Menu>,
    past: Vec<Flow>,
    future: Vec<Flow>,
    /// Mudanças seguidas no mesmo campo viram um só passo do desfazer.
    last_key: Option<String>,
    focus: FocusHandle,
    skills: Vec<String>,
}

impl Workspace {
    pub fn show_flows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Flows;
        if self.editor.is_none() {
            if let Some(id) = self.flows.first().map(|f| f.id) {
                self.edit_flow(id, window, cx);
            }
        }
        match &self.editor {
            Some(e) => window.focus(&e.focus, cx),
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    pub fn edit_flow(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = self.flows.iter().find(|f| f.id == id).map(|f| f.flow.clone()) else {
            return;
        };
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(flow.name.clone())
                .placeholder("Nome do fluxo")
        });
        let sub = cx.subscribe_in(&title, window, |this, input, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                let name = input.read(cx).value().to_string();
                if this.editor.as_ref().is_some_and(|e| e.flow.name != name) {
                    this.edit(Some("nome".into()), window, cx, |f| {
                        f.name = name;
                        Ok(())
                    });
                }
            }
        });
        let skills = self.editor.take().map(|e| e.skills).unwrap_or_default();
        let unknown = skills.is_empty();
        let focus = cx.focus_handle();
        self.editor = Some(Editor {
            id,
            flow,
            board: Board::default(),
            selected: None,
            fields: None,
            title,
            _title_sub: sub,
            menu: None,
            past: vec![],
            future: vec![],
            last_key: None,
            focus,
            skills,
        });
        if unknown {
            let work = cx.background_spawn(async { installed_skills() });
            cx.spawn(async move |this, cx| {
                let found = work.await;
                this.update(cx, |this, cx| {
                    if let Some(e) = &mut this.editor {
                        e.skills = found;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    fn create_flow(&mut self, flow: Flow, window: &mut Window, cx: &mut Context<Self>) {
        match self.store.add_flow(&flow) {
            Ok(id) => {
                self.flows.push(SavedFlow { id, flow });
                self.edit_flow(id, window, cx);
                self.show_flows(window, cx);
            }
            Err(e) => self.say(format!("Não consegui criar o fluxo: {e:#}"), true, cx),
        }
    }

    pub fn remove_flow(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.close_modal(window, cx);
        match self.store.remove_flow(id) {
            Ok(()) => {
                self.flows.retain(|f| f.id != id);
                self.editor = None;
                self.load_boards(cx);
                self.show_flows(window, cx);
            }
            Err(e) => self.say(format!("Não removi o fluxo: {e:#}"), true, cx),
        }
    }

    // ---- mudanças ----

    fn save_editor(&mut self, cx: &mut Context<Self>) {
        let Some(e) = &self.editor else { return };
        let (id, flow) = (e.id, e.flow.clone());
        let result = self.store.save_flow(id, &flow);
        if let Some(saved) = self.flows.iter_mut().find(|f| f.id == id) {
            saved.flow = flow;
        }
        if let Err(e) = result {
            self.say(format!("Não consegui salvar: {e:#}"), true, cx);
        }
        cx.notify();
    }

    /// Toda mudança passa por aqui: guarda o desfazer, salva e explica a recusa.
    fn edit<T>(
        &mut self,
        key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Flow) -> Result<T, String>,
    ) -> Option<T> {
        let e = self.editor.as_mut()?;
        let before = e.flow.clone();
        match change(&mut e.flow) {
            Err(why) => {
                e.flow = before;
                self.say(why, false, cx);
                None
            }
            Ok(value) => {
                if e.flow != before {
                    if key.is_none() || key != e.last_key {
                        e.past.push(before);
                        if e.past.len() > HISTORY {
                            e.past.remove(0);
                        }
                    }
                    e.last_key = key;
                    e.future.clear();
                    if e.selected.is_some_and(|s| e.flow.step(s).is_none()) {
                        self.select_step(None, window, cx);
                    }
                    // Um arrasto só vai para o disco quando termina.
                    if !matches!(self.board_drag, Some(Drag::Move { .. })) {
                        self.save_editor(cx);
                    }
                }
                Some(value)
            }
        }
    }

    fn travel(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = &mut self.editor else { return };
        let Some(flow) = (if back { e.past.pop() } else { e.future.pop() }) else { return };
        let now = std::mem::replace(&mut e.flow, flow);
        if back {
            e.future.push(now)
        } else {
            e.past.push(now)
        }
        e.last_key = None;
        e.menu = None;
        let (title, name) = (e.title.clone(), e.flow.name.clone());
        let selected = e.selected.filter(|s| e.flow.step(*s).is_some());
        title.update(cx, |t, cx| t.set_value(name, window, cx));
        self.select_step(selected, window, cx);
        self.save_editor(cx);
    }

    fn select_step(&mut self, step: Option<StepId>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = &mut self.editor else { return };
        e.selected = step;
        e.last_key = None;
        let Some(def) = step.and_then(|s| e.flow.step(s)).cloned() else {
            e.fields = None;
            cx.notify();
            return;
        };
        // O painel abre agora e ainda vai tomar um pedaço do quadro.
        let panel = if e.fields.is_none() { PANEL } else { 0. };
        e.board.reveal(&def, panel);
        let id = def.id;
        let mut input = |value: String, hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(hint))
        };
        let name = input(def.name.clone(), "Nome da etapa", cx);
        let model = input(def.model.clone(), "Padrão do agente", cx);
        let skills = input(def.skills.join(", "), "tdd, code-review", cx);
        let hint = match def.kind {
            Kind::Command => "npm test",
            Kind::Human => "O que conferir antes de seguir",
            _ => "O que este agente deve fazer",
        };
        let text = cx.new(|cx| {
            TextareaState::new(window, cx).default_value(def.text.clone()).placeholder(hint)
        });
        let watch = |field: &Entity<InputState>,
                     key: &'static str,
                     set: fn(&mut Step, String),
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            cx.subscribe_in(field, window, move |this, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    this.set_step(id, Some(key), window, cx, |s| set(s, value));
                }
            })
        };
        let subs = vec![
            watch(&name, "nome", |s, v| s.name = v, window, cx),
            watch(&model, "modelo", |s, v| s.model = v.trim().into(), window, cx),
            watch(&skills, "skills", |s, v| s.skills = split_skills(&v), window, cx),
            cx.subscribe_in(&text, window, move |this, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    this.set_step(id, Some("texto"), window, cx, |s| s.text = value);
                }
            }),
        ];
        if let Some(e) = &mut self.editor {
            e.fields = Some(Fields { name, text, model, skills, _subs: subs });
        }
        cx.notify();
    }

    fn set_step(
        &mut self,
        id: StepId,
        key: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Step),
    ) {
        self.edit(key.map(|k| format!("{id}-{k}")), window, cx, |f| {
            if let Some(s) = f.step_mut(id) {
                change(s);
            }
            Ok(())
        });
    }

    /// Cria uma etapa e já a deixa escolhida.
    fn add_step(
        &mut self,
        kind: Kind,
        from: Option<(StepId, Exit)>,
        at: Option<P>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.edit(None, window, cx, |f| f.add(kind, from, at)) {
            self.select_step(Some(id), window, cx);
        }
    }

    fn remove_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = &mut self.editor else { return };
        let Some(id) = e.selected else { return };
        if e.flow.step(id).is_some_and(|s| s.kind == Kind::Start) {
            self.say("A tarefa é o começo do fluxo e não pode ser removida.", false, cx);
            return;
        }
        let focus = e.focus.clone();
        self.edit(None, window, cx, |f| {
            f.remove(id);
            Ok(())
        });
        window.focus(&focus, cx);
    }

    fn nudge(&mut self, dx: f32, dy: f32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.editor.as_ref().and_then(|e| e.selected) {
            self.set_step(id, Some("lugar"), window, cx, |s| {
                s.x += dx;
                s.y += dy;
            });
        }
    }

    // ---- mouse ----

    /// O quadro que está na tela: o do editor ou o do fluxo aberto.
    fn board_mut(&mut self) -> Option<&mut Board> {
        match self.page {
            Page::Flows => self.editor.as_mut().map(|e| &mut e.board),
            Page::Task => self.active.and_then(|id| self.runs.get_mut(&id)).map(|r| &mut r.board),
            Page::Harnesses | Page::Compare | Page::Kanban => None,
        }
    }

    fn board_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.board_mut().map(|b| b.locate(e.position)) else { return };
        cx.notify();
        if self.page == Page::Task {
            if let Some(live) = self.active.and_then(|id| self.runs.get_mut(&id)) {
                live.selected = board::step_at(&live.run.flow, at);
                if live.selected.is_none() {
                    self.board_drag = Some(Drag::Pan(e.position));
                }
            }
            return;
        }
        let Some(editor) = &mut self.editor else { return };
        window.focus(&editor.focus, cx);
        if editor.menu.take().is_some() {
            return;
        }
        match board::hit(&editor.flow, at) {
            Hit::Port(from, exit) => {
                self.board_drag = Some(Drag::Pull { from, exit, at, start: at });
            }
            Hit::Step(step) => {
                let grab = editor.flow.step(step).map_or((0., 0.), |s| (at.0 - s.x, at.1 - s.y));
                self.board_drag = Some(Drag::Move { step, grab, moved: false });
                if editor.selected != Some(step) {
                    self.select_step(Some(step), window, cx);
                }
            }
            Hit::Link(from, exit, to) => {
                editor.menu = Some(Menu { at, origin: Origin::Link(from, exit, to), drop: None });
            }
            Hit::Empty => {
                self.board_drag = Some(Drag::Pan(e.position));
                self.select_step(None, window, cx);
            }
        }
    }

    fn board_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut drag) = self.board_drag.clone() else { return };
        // Soltou fora da janela: o aviso do botão não chegou.
        if e.pressed_button != Some(MouseButton::Left) {
            self.board_drag = None;
            self.save_editor(cx);
            return;
        }
        let Some(b) = self.board_mut() else { return };
        let at = b.locate(e.position);
        match &mut drag {
            Drag::Pan(last) => {
                b.pan((e.position.x - last.x).into(), (e.position.y - last.y).into());
                *last = e.position;
            }
            Drag::Pull { at: end, .. } => *end = at,
            Drag::Move { step, grab, moved } => {
                let (id, x, y) = (*step, (at.0 - grab.0).round(), (at.1 - grab.1).round());
                let far = self
                    .editor
                    .as_ref()
                    .and_then(|e| e.flow.step(id))
                    .is_some_and(|s| (s.x - x).hypot(s.y - y) > 4.);
                // Um clique que treme não conta como mudança.
                if *moved || far {
                    if !std::mem::replace(moved, true) {
                        if let Some(e) = &mut self.editor {
                            e.last_key = None;
                        }
                    }
                    self.set_step(id, Some("arrasto"), window, cx, |s| {
                        s.x = x;
                        s.y = y;
                    });
                }
            }
        }
        self.board_drag = Some(drag);
        cx.notify();
    }

    fn board_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.board_drag.take() else { return };
        cx.notify();
        let Some(editor) = &mut self.editor else { return };
        match drag {
            Drag::Move { moved, .. } => {
                editor.last_key = None;
                if moved {
                    self.save_editor(cx);
                }
            }
            Drag::Pan(_) => {}
            Drag::Pull { from, exit, at, start } => {
                let clicked = (at.0 - start.0).hypot(at.1 - start.1) < 8.;
                match board::step_at(&editor.flow, at).filter(|_| !clicked) {
                    Some(to) => {
                        self.edit(None, window, cx, |f| f.link(from, exit, to));
                    }
                    None => {
                        let drop = (!clicked).then_some((at.0, at.1 - 26.));
                        editor.menu = Some(Menu { at, origin: Origin::Exit(from, exit), drop });
                    }
                }
            }
        }
    }

    fn board_scroll(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(b) = self.board_mut() else { return };
        let (dx, dy) = match e.delta {
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
            ScrollDelta::Lines(p) => (p.x * 40., p.y * 40.),
        };
        if e.modifiers.control {
            b.zoom_by((dy / 300.).exp(), Some(e.position));
        } else if e.modifiers.shift && dx == 0. {
            b.pan(dy, 0.);
        } else {
            b.pan(dx, dy);
        }
        cx.notify();
    }

    pub fn zoom_board(&mut self, factor: Option<f32>, cx: &mut Context<Self>) {
        if let Some(b) = self.board_mut() {
            match factor {
                Some(f) => b.zoom_by(f, None),
                None => b.request_fit(),
            }
        }
        cx.notify();
    }

    /// Liga o mouse ao quadro. Serve ao editor e ao fluxo rodando.
    pub fn board_events(
        &self,
        id: &'static str,
        picture: Div,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let up =
            cx.listener(|this: &mut Self, _: &MouseUpEvent, window, cx| this.board_up(window, cx));
        let out =
            cx.listener(|this: &mut Self, _: &MouseUpEvent, window, cx| this.board_up(window, cx));
        picture
            .id(id)
            .cursor(match self.board_drag {
                Some(Drag::Pan(_)) => CursorStyle::ClosedHand,
                Some(Drag::Pull { .. }) => CursorStyle::Crosshair,
                _ => CursorStyle::Arrow,
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e, window, cx| this.board_down(e, window, cx)),
            )
            .on_mouse_move(cx.listener(|this, e, window, cx| this.board_move(e, window, cx)))
            .on_mouse_up(MouseButton::Left, up)
            .on_mouse_up_out(MouseButton::Left, out)
            .on_scroll(cx.listener(|this, e, _, cx| this.board_scroll(e, cx)))
    }

    // ---- tela ----

    /// Os fluxos salvos, como abas na barra de título.
    pub fn render_flow_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.flows.iter().map(|f| {
            let id = f.id;
            let on = self.editor.as_ref().is_some_and(|e| e.id == id);
            chip(("fluxo", id as u64), on)
                .child(if f.flow.name.trim().is_empty() {
                    "Sem nome".into()
                } else {
                    f.flow.name.clone()
                })
                .on_click(cx.listener(move |this, _, window, cx| this.edit_flow(id, window, cx)))
        });
        still()
            .id("lista-de-fluxos")
            .min_w_0()
            .overflow_x_scroll()
            .flex()
            .items_center()
            .gap(px(6.))
            .children(list)
            .child(
                chip("novo-fluxo", false)
                    .gap(px(6.))
                    .text_color(muted())
                    .child(Icon::new(IconName::Plus).size(px(13.)))
                    .child("Novo fluxo")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.create_flow(Flow::empty("Novo fluxo"), window, cx)
                    })),
            )
            .child(
                chip("novo-ralph", false)
                    .gap(px(6.))
                    .text_color(muted())
                    .child(Icon::new(IconName::Plus).size(px(13.)))
                    .child("Novo Ralph")
                    .tooltip(tip("Um agente e um teste, até o teste passar ou o limite acabar"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.create_flow(model::ralph(), window, cx)
                    })),
            )
    }

    pub fn render_flows(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(e) = &mut self.editor {
            e.board.settle(&e.flow);
        }
        let page = div().size_full().flex().flex_col().bg(base());
        let Some(e) = &self.editor else {
            return page
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .items_center()
                        .justify_center()
                        .text_color(muted())
                        .child("Crie um fluxo para dizer quem faz, quem revisa e quem entrega.")
                        .child(primary(
                            "primeiro-fluxo",
                            "Novo fluxo",
                            cx.listener(|this, _, window, cx| {
                                this.create_flow(Flow::empty("Novo fluxo"), window, cx)
                            }),
                        )),
                )
                .into_any_element();
        };
        page.child(self.render_editor_bar(e, cx))
            .child(div().flex_1().min_h_0().flex().child(self.render_editor_board(e, cx)).children(
                self.render_step_panel(e, cx).map(|panel| {
                    div().flex_none().w(px(PANEL)).h_full().overflow_hidden().child(motion::slide(
                        "painel-etapa",
                        24.,
                        true,
                        panel,
                    ))
                }),
            ))
            .into_any_element()
    }

    fn render_editor_bar(&self, e: &Editor, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, copy) = (e.id, e.flow.clone());
        let faded = |on: bool| if on { 1. } else { 0.35 };
        div()
            .flex_none()
            .h(px(52.))
            .px(px(16.))
            .border_b_1()
            .border_color(line())
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().w(px(260.)).min_w(px(120.)).child(Input::new(&e.title)))
            .child(
                icon_button(
                    "desfazer",
                    Lucide::Undo2,
                    "Desfazer (Ctrl Z)",
                    cx.listener(|t, _, w, cx| t.travel(true, w, cx)),
                )
                .opacity(faded(!e.past.is_empty())),
            )
            .child(
                icon_button(
                    "refazer",
                    Lucide::Redo2,
                    "Refazer (Ctrl Shift Z)",
                    cx.listener(|t, _, w, cx| t.travel(false, w, cx)),
                )
                .opacity(faded(!e.future.is_empty())),
            )
            .child(icon_button(
                "duplicar-fluxo",
                Lucide::Copy,
                "Duplicar fluxo",
                cx.listener(move |t, _, w, cx| {
                    let mut flow = copy.clone();
                    flow.name = format!("{} (cópia)", flow.name);
                    t.create_flow(flow, w, cx)
                }),
            ))
            .child(icon_button(
                "remover-fluxo",
                Lucide::Trash,
                "Remover fluxo",
                cx.listener(move |t, _, w, cx| t.open_modal(Modal::RemoveFlow(id), w, cx)),
            ))
            .child(div().flex_1())
            .child(
                chip("fluxo-de-agentes", e.flow.agents)
                    .gap(px(6.))
                    .children(e.flow.agents.then(|| Icon::new(IconName::Check).size(px(13.))))
                    .child("Agentes podem usar")
                    .tooltip(tip("Um agente pode executar este fluxo numa tarefa do quadro"))
                    .on_click(cx.listener(|t, _, w, cx| {
                        t.edit(None, w, cx, |f| {
                            f.agents = !f.agents;
                            Ok(())
                        });
                    })),
            )
            .child(primary(
                "usar-fluxo",
                "Usar este fluxo",
                cx.listener(move |t, _, w, cx| t.open_new_task_with_flow(id, w, cx)),
            ))
    }

    fn render_editor_board(&self, e: &Editor, cx: &mut Context<Self>) -> impl IntoElement {
        let analysis = e.flow.analyze();
        let mut extra = Extra { editable: true, ..Default::default() };
        if let Some(Drag::Pull { from, exit, at, .. }) = &self.board_drag {
            extra.pulling = Some((*from, *exit, *at));
            extra.target = board::step_at(&e.flow, *at).filter(|t| t != from);
        }
        let picture = board::draw(&e.board, &e.flow, extra, |s| Look {
            harness: Some(self.harness(&s.harness)),
            selected: e.selected == Some(s.id),
            state: None,
            lane: analysis.lanes.get(&s.id).cloned().unwrap_or_default(),
        });
        let adders = KINDS.map(|kind| {
            let icon = board::kind_icon(kind);
            div()
                .id(SharedString::from(format!("adicionar-{kind:?}")))
                .h(px(32.))
                .px(px(11.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.5))
                .cursor_pointer()
                .hover(|s| s.bg(hover()))
                .child(Icon::new(icon).size(px(15.)).text_color(muted()))
                .child(add_label(kind))
                .on_click(cx.listener(move |t, _, w, cx| {
                    let from = t.editor.as_ref().and_then(|e| e.flow.free_exit(e.selected));
                    t.add_step(kind, from, None, w, cx)
                }))
        });
        let warning = analysis.problems.into_iter().next().map(|p| self.render_problem(e, p, cx));
        div()
            .key_context("Board")
            .track_focus(&e.focus)
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .on_action(cx.listener(|t, _: &RemoveStep, w, cx| t.remove_step(w, cx)))
            .on_action(cx.listener(|t, _: &UndoFlow, w, cx| t.travel(true, w, cx)))
            .on_action(cx.listener(|t, _: &RedoFlow, w, cx| t.travel(false, w, cx)))
            .on_action(cx.listener(|t, _: &StepLeft, w, cx| t.nudge(-10., 0., w, cx)))
            .on_action(cx.listener(|t, _: &StepRight, w, cx| t.nudge(10., 0., w, cx)))
            .on_action(cx.listener(|t, _: &StepUp, w, cx| t.nudge(0., -10., w, cx)))
            .on_action(cx.listener(|t, _: &StepDown, w, cx| t.nudge(0., 10., w, cx)))
            .child(self.board_events("quadro", picture, cx))
            .child(floating().top(px(12.)).left(px(12.)).p(px(4.)).children(adders))
            .children(warning)
            .child(zoom_controls(e.board.zoom, cx))
            .children(e.menu.as_ref().map(|m| self.render_menu(e, m, cx)))
    }

    fn render_problem(&self, e: &Editor, p: Problem, cx: &mut Context<Self>) -> impl IntoElement {
        let step = p.step();
        let open = matches!(p, Problem::Open(..));
        floating()
            .id("problema")
            .bottom(px(12.))
            .left(px(12.))
            .max_w(px(420.))
            .px(px(12.))
            .py(px(8.))
            .gap(px(10.))
            .border_color(if p.blocks() { coral() } else { line_strong() })
            .text_size(px(12.5))
            .cursor_pointer()
            .child(div().flex_1().min_w_0().child(p.text(&e.flow)))
            .when(open, |d| {
                d.child(div().flex_none().font_weight(FontWeight::MEDIUM).child("Criar Juntar"))
            })
            .on_click(cx.listener(move |t, _, w, cx| {
                let Some(step) = step else { return };
                if open {
                    if let Some(id) = t.edit(None, w, cx, |f| f.close_split(step)) {
                        t.select_step(Some(id), w, cx);
                    }
                } else {
                    t.select_step(Some(step), w, cx);
                }
            }))
    }

    fn render_menu(&self, e: &Editor, menu: &Menu, cx: &mut Context<Self>) -> impl IntoElement {
        let (x, y) = e.board.local(menu.at);
        let (w, h) = e.board.size();
        let origin = menu.origin;
        let drop = menu.drop;
        let title = match origin {
            Origin::Link(..) => "Inserir aqui",
            Origin::Exit(..) => "Nova etapa",
        };
        let row = |id: SharedString, icon: Icon, label: SharedString| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(9.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(9.))
                .text_size(px(12.5))
                .cursor_pointer()
                .hover(|s| s.bg(hover()))
                .child(icon.size(px(15.)))
                .child(div().min_w_0().truncate().child(label))
        };
        let kinds: Vec<_> = KINDS
            .iter()
            .map(|kind| {
                let kind = *kind;
                let icon = board::kind_icon(kind);
                row(
                    format!("menu-{kind:?}").into(),
                    Icon::new(icon).text_color(muted()),
                    add_label(kind).into(),
                )
                .on_click(cx.listener(move |t, _, w, cx| {
                    t.close_menu();
                    match origin {
                        Origin::Exit(from, exit) => {
                            t.add_step(kind, Some((from, exit)), drop, w, cx)
                        }
                        Origin::Link(from, exit, to) => {
                            if let Some(id) =
                                t.edit(None, w, cx, |f| f.insert(kind, from, exit, to))
                            {
                                t.select_step(Some(id), w, cx);
                            }
                        }
                    }
                }))
            })
            .collect();
        // Pelo menu também dá para ligar sem arrastar.
        let existing: Vec<_> = match origin {
            Origin::Exit(from, exit) => {
                let taken = e.flow.step(from).map(|s| s.targets(exit).to_vec()).unwrap_or_default();
                e.flow
                    .steps
                    .iter()
                    .filter(|s| s.kind != Kind::Start && s.id != from && !taken.contains(&s.id))
                    .map(|s| {
                        let to = s.id;
                        row(
                            format!("ligar-{to}").into(),
                            Icon::new(IconName::ArrowRight),
                            s.name.clone().into(),
                        )
                        .on_click(cx.listener(move |t, _, w, cx| {
                            t.close_menu();
                            t.edit(None, w, cx, |f| f.link(from, exit, to));
                        }))
                    })
                    .collect()
            }
            Origin::Link(from, exit, to) => {
                vec![row(
                    "desligar".into(),
                    Icon::new(IconName::Close).text_color(coral()),
                    "Remover ligação".into(),
                )
                .on_click(cx.listener(move |t, _, w, cx| {
                    t.close_menu();
                    t.edit(None, w, cx, |f| {
                        f.unlink(from, exit, to);
                        Ok(())
                    });
                }))]
            }
        };
        let is_exit = matches!(origin, Origin::Exit(..));
        div()
            .id("menu-do-quadro")
            .absolute()
            .left(px(x.min(w - 232.).max(8.)))
            .top(px(y.min(h - 330.).max(8.)))
            .w(px(224.))
            .max_h(px(322.))
            .overflow_y_scroll()
            .p(px(5.))
            .rounded(px(9.))
            .border_1()
            .border_color(line_strong())
            .bg(raised())
            .shadow_lg()
            .occlude()
            .child(div().px(px(9.)).py(px(5.)).child(field_label(title)))
            .children(kinds)
            .when(is_exit && !existing.is_empty(), |d| {
                d.child(div().px(px(9.)).py(px(5.)).child(field_label("Ligar a")))
            })
            .children(existing)
    }

    fn close_menu(&mut self) {
        if let Some(e) = &mut self.editor {
            e.menu = None;
        }
    }

    fn render_step_panel(&self, e: &Editor, cx: &mut Context<Self>) -> Option<AnyElement> {
        let def = e.selected.and_then(|s| e.flow.step(s))?;
        let fields = e.fields.as_ref()?;
        let id = def.id;
        let block = |label: &'static str, body: AnyElement| {
            div().flex().flex_col().gap(px(6.)).child(field_label(label)).child(body)
        };
        let agent = def.kind == Kind::Agent;
        let uses_agent = agent || def.kind == Kind::Join;
        let sources = e.flow.conversation_sources(id);
        let conversations =
            std::iter::once(None).chain(sources.iter().copied().map(Some)).map(|from| {
                let label = from.map_or_else(
                    || "Nova conversa".to_string(),
                    |source| {
                        format!(
                            "Continuar de {}",
                            e.flow.step(source).map_or("", |s| s.name.as_str())
                        )
                    },
                );
                chip(
                    SharedString::from(format!("conversa-{from:?}")),
                    def.conversation_from == from,
                )
                .max_w(px(PANEL - 32.))
                .child(div().min_w_0().truncate().child(label))
                .on_click(cx.listener(move |t, _, w, cx| {
                    t.set_step(id, None, w, cx, |s| s.conversation_from = from);
                }))
            });
        let harnesses = self.harnesses.iter().map(|h| {
            let (on, installed) = (h.id == def.harness, self.is_installed(&h.id));
            let harness = h.id.clone();
            chip(SharedString::from(format!("etapa-agente-{}", h.id)), on)
                .gap(px(6.))
                .children(agent_icon(&h.id).map(|i| i.size(px(13.))))
                .child(h.name.clone())
                .when(!installed, |d| d.opacity(0.42))
                .on_click(cx.listener(move |t, _, w, cx| {
                    let harness = harness.clone();
                    t.set_step(id, None, w, cx, |s| {
                        // O modelo de um agente não serve para outro.
                        if s.harness != harness {
                            s.model.clear();
                        }
                        s.harness = harness;
                    });
                    t.select_step(Some(id), w, cx);
                }))
        });
        let wanted = fields.skills.read(cx).value().to_string();
        let last = wanted.rsplit(',').next().unwrap_or("").trim().to_lowercase();
        let suggestions: Vec<_> = e
            .skills
            .iter()
            .filter(|s| !last.is_empty() && s.contains(&last) && !def.skills.contains(s))
            .take(6)
            .map(|name| {
                let name = name.clone();
                chip(SharedString::from(format!("skill-{name}")), false)
                    .font_family(MONO)
                    .text_size(px(11.5))
                    .child(format!("/{name}"))
                    .on_click(cx.listener(move |t, _, w, cx| t.pick_skill(id, &name, w, cx)))
            })
            .collect();
        let toggle = |key: &'static str, label: &'static str, on: bool, set: fn(&mut Step)| {
            div()
                .id(key)
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(ring)
                .text_size(px(13.))
                .child(div().flex_1().child(label))
                // Só mostra o estado; quem recebe o clique é a linha.
                .child(
                    Switch::new(SharedString::from(format!("{key}-estado")))
                        .checked(on)
                        .tab_stop(false),
                )
                .on_click(cx.listener(move |t, _, w, cx| t.set_step(id, None, w, cx, set)))
        };
        let returns = def.exits().contains(&Exit::No);
        let step_count = |key: &'static str, icon: Icon, tip: &'static str, by: i32| {
            icon_button(
                key,
                icon,
                tip,
                cx.listener(move |t, _, w, cx| {
                    // No Ralph o limite é do fluxo inteiro e conta a primeira tentativa.
                    t.edit(None, w, cx, |f| {
                        if let Some(n) = &mut f.attempts {
                            *n = n.saturating_add_signed(by).clamp(1, model::MAX_ATTEMPTS);
                        } else if let Some(s) = f.step_mut(id) {
                            s.max_returns = s.max_returns.saturating_add_signed(by).clamp(1, 20);
                        }
                        Ok(())
                    });
                }),
            )
        };
        let deadline = |key: &'static str, icon: Icon, tip: &'static str, more: bool| {
            icon_button(
                key,
                icon,
                tip,
                cx.listener(move |t, _, w, cx| {
                    t.edit(None, w, cx, |f| {
                        f.minutes = Some(model::step_minutes(f.minutes, more));
                        Ok(())
                    });
                }),
            )
        };
        let exits = def.exits().iter().map(|exit| {
            let targets: Vec<String> = def
                .targets(*exit)
                .iter()
                .filter_map(|t| e.flow.step(*t))
                .map(|s| s.name.clone())
                .collect();
            let to = match (targets.is_empty(), exit) {
                (true, Exit::No) => "chama você".to_string(),
                (true, _) => "termina o fluxo".into(),
                _ => targets.join(" e "),
            };
            div()
                .flex()
                .gap(px(8.))
                .text_size(px(13.))
                .child(div().flex_none().text_color(muted()).child(def.exit_label(*exit)))
                .child(div().flex_1().min_w_0().text_right().child(to))
        });
        let start = def.kind == Kind::Start;
        Some(
            div()
                .id("painel-da-etapa")
                .w(px(PANEL))
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .border_l_1()
                .border_color(line())
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(board::step_tile(def.kind, Some(&self.harness(&def.harness)), 26.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(board::kind_label(def.kind)),
                        )
                        .when(!start, |d| {
                            d.child(icon_button(
                                "remover-etapa",
                                Lucide::Trash,
                                "Remover etapa (Delete)",
                                cx.listener(|t, _, w, cx| t.remove_step(w, cx)),
                            ))
                        })
                        .child(icon_button(
                            "fechar-painel",
                            IconName::Close,
                            "Fechar",
                            cx.listener(|t, _, w, cx| t.select_step(None, w, cx)),
                        )),
                )
                .when(start, |d| {
                    d.child(
                        div().text_size(px(13.)).line_height(px(20.)).text_color(muted()).child(
                            "Todo fluxo começa pelo pedido que você escreve ao usá-lo. Cada etapa \
                             recebe esse pedido e o que a anterior respondeu.",
                        ),
                    )
                })
                .when(!start, |d| {
                    d.child(block("Nome", Input::new(&fields.name).into_any_element()))
                })
                .when(uses_agent, |d| {
                    let label = if agent { "Quem trabalha" } else { "Quem resolve conflitos" };
                    d.child(block(
                        label,
                        div().flex().flex_wrap().gap(px(6.)).children(harnesses).into_any_element(),
                    ))
                    .when(self.harness(&def.harness).takes_model(), |d| {
                        d.child(block("Modelo", Input::new(&fields.model).into_any_element()))
                    })
                })
                .when(matches!(def.kind, Kind::Agent | Kind::Command | Kind::Human), |d| {
                    let label = match def.kind {
                        Kind::Command => "Comando",
                        Kind::Human => "O que conferir",
                        _ => "Instruções",
                    };
                    let h = if agent { 120. } else { 76. };
                    d.child(block(label, Textarea::new(&fields.text).h(px(h)).into_any_element()))
                })
                .when(agent, |d| {
                    d.child(block(
                        "Conversa",
                        div().flex().flex_col().gap(px(8.))
                            .child(div().flex().flex_wrap().gap(px(6.)).children(conversations))
                            .child(div().text_size(px(12.)).text_color(muted()).child(
                                "Continuar mantém o histórico no mesmo terminal. Só aparecem etapas \
                                 anteriores no mesmo caminho, com o mesmo agente e modelo. Se o \
                                 terminal fechar, uma conversa nova recebe a tarefa e o resumo."
                            ))
                            .when(def.review && def.conversation_from.is_some(), |d| {
                                d.child(div().text_size(px(12.)).text_color(coral()).child(
                                    "Esta revisão compartilha o histórico de quem fez o trabalho. \
                                     Escolha Nova conversa para uma revisão independente."
                                ))
                            })
                            .when(def.conversation_from.is_some_and(|s| !sources.contains(&s)), |d| {
                                d.child(div().text_size(px(12.)).text_color(coral()).child(
                                    "A etapa escolhida não é mais compatível. Escolha outra conversa."
                                ))
                            })
                            .into_any_element(),
                    ))
                    .child(block(
                        "Skills, na ordem de uso",
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(Input::new(&fields.skills))
                            .when(!suggestions.is_empty(), |d| {
                                d.child(div().flex().flex_wrap().gap(px(6.)).children(suggestions))
                            })
                            .into_any_element(),
                    ))
                    .child(toggle("revisao", "É uma revisão", def.review, |s| {
                        s.review = !s.review;
                        // Uma revisão nasce sem mexer no código; dá para mudar depois.
                        s.writes = !s.review;
                        let (from, to) =
                            if s.review { (Exit::Next, Exit::Ok) } else { (Exit::Ok, Exit::Next) };
                        if let Some(list) = s.links.remove(&from) {
                            s.links.insert(to, list);
                        }
                    }))
                    .child(toggle(
                        "altera",
                        "Pode alterar arquivos",
                        def.writes,
                        |s| s.writes = !s.writes,
                    ))
                })
                .when(returns, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(13.))
                            .child(div().flex_1().child(if e.flow.attempts.is_some() {
                                "Tentativas no total"
                            } else {
                                "Devoluções antes de chamar você"
                            }))
                            .child(step_count("menos", Icon::new(IconName::Minus), "Menos", -1))
                            .child(
                                div()
                                    .w(px(20.))
                                    .text_center()
                                    .child(e.flow.attempts.unwrap_or(def.max_returns).to_string()),
                            )
                            .child(step_count("mais", Icon::new(IconName::Plus), "Mais", 1)),
                    )
                })
                .when(returns && e.flow.attempts.is_some(), |d| {
                    let now = e.flow.minutes.map_or("sem".into(), |m| format!("{m} min"));
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(13.))
                            .child(div().flex_1().child("Prazo de trabalho"))
                            .child(deadline(
                                "menos-prazo",
                                Icon::new(IconName::Minus),
                                "Menos",
                                false,
                            ))
                            .child(div().w(px(60.)).text_center().child(now))
                            .child(deadline("mais-prazo", Icon::new(IconName::Plus), "Mais", true)),
                    )
                })
                .child(block(
                    "Para onde vai",
                    div().flex().flex_col().gap(px(6.)).children(exits).into_any_element(),
                ))
                .into_any_element(),
        )
    }

    fn pick_skill(&mut self, id: StepId, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) =
            self.editor.as_ref().and_then(|e| e.fields.as_ref()).map(|f| f.skills.clone())
        else {
            return;
        };
        let text = input.read(cx).value().to_string();
        let mut all = split_skills(text.rsplit_once(',').map_or("", |(head, _)| head));
        all.push(name.into());
        input.update(cx, |i, cx| {
            i.set_value(format!("{}, ", all.join(", ")), window, cx);
            i.focus(window, cx);
        });
        self.set_step(id, Some("skills"), window, cx, |s| s.skills = all);
    }
}

fn add_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Join => "Juntar",
        kind => board::kind_label(kind),
    }
}

fn floating() -> Div {
    div()
        .absolute()
        .flex()
        .items_center()
        .rounded(px(9.))
        .border_1()
        .border_color(line_strong())
        .bg(raised())
        .occlude()
}

pub fn zoom_controls(zoom: f32, cx: &mut Context<Workspace>) -> Div {
    floating()
        .bottom(px(12.))
        .right(px(12.))
        .p(px(3.))
        .child(icon_button(
            "afastar",
            IconName::Minus,
            "Afastar",
            cx.listener(|t, _, _, cx| t.zoom_board(Some(1. / 1.2), cx)),
        ))
        .child(
            div()
                .w(px(40.))
                .text_center()
                .text_size(px(11.5))
                .text_color(muted())
                .child(format!("{}%", (zoom * 100.).round())),
        )
        .child(icon_button(
            "aproximar",
            IconName::Plus,
            "Aproximar",
            cx.listener(|t, _, _, cx| t.zoom_board(Some(1.2), cx)),
        ))
        .child(icon_button(
            "enquadrar",
            Lucide::Maximize,
            "Ver tudo",
            cx.listener(|t, _, _, cx| t.zoom_board(None, cx)),
        ))
}

/// Aceita vírgula ou espaço, com ou sem a barra da frente.
fn split_skills(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for name in text.split([',', ' ', '\n']).map(|s| s.trim().trim_start_matches(['/', '$'])) {
        if !name.is_empty() && !out.iter().any(|s| s == name) {
            out.push(name.into());
        }
    }
    out
}

/// Nomes das skills instaladas para o Claude e o Codex; só servem de sugestão.
fn installed_skills() -> Vec<String> {
    let Some(home) = dirs::home_dir() else { return vec![] };
    let mut out = vec![];
    for place in [".claude/skills", ".agents/skills", ".codex/skills", ".claude/plugins/cache"] {
        collect_skills(&home.join(place), 7, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

fn collect_skills(dir: &Path, depth: usize, out: &mut Vec<String>) {
    if dir.join("SKILL.md").is_file() {
        out.extend(dir.file_name().map(|n| n.to_string_lossy().to_lowercase()));
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut dirs: Vec<PathBuf> =
        entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.retain(|p| p.file_name().is_none_or(|n| n != "node_modules" && n != ".git"));
    for dir in dirs {
        collect_skills(&dir, depth - 1, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_lists() {
        assert_eq!(split_skills("/tdd, code-review tdd,, $pr"), ["tdd", "code-review", "pr"]);
        assert!(split_skills(" , ").is_empty());
    }

    #[test]
    fn finds_skills_in_nested_folders() {
        let dir = tempfile::tempdir().unwrap();
        for p in ["tdd", "plugin/1.0/skills/pr", "node_modules/x"] {
            std::fs::create_dir_all(dir.path().join(p)).unwrap();
            std::fs::write(dir.path().join(p).join("SKILL.md"), "x").unwrap();
        }
        let mut out = vec![];
        collect_skills(dir.path(), 7, &mut out);
        out.sort();
        assert_eq!(out, ["pr", "tdd"]);
    }
}
