//! Tela dividida em dois painéis. O painel em foco é o de sempre (`active` e a aba da
//! tarefa); o outro guarda o que mostra. Assim atalhos, alterações e avisos seguem o foco.

use gpui::{
    div, prelude::*, px, relative, AnyElement, App, Context, CursorStyle, DragMoveEvent,
    FocusHandle, FontWeight, KeyBinding, KeyDownEvent, ScrollHandle, SharedString, Window,
};
use gpui_component::{Icon, IconName};
use gpui_kit_assets::IconName as Lucide;

use super::{theme::*, widgets::*, workspace::*};
use crate::{flow::model::StepId, harness, term::Status};

gpui::actions!(enxame, [SplitRight, SplitDown, PanelLeft, PanelRight, PanelUp, PanelDown,]);

/// Menor que isto um terminal deixa de ser útil.
const MIN_WIDTH: f32 = 300.;
const MIN_HEIGHT: f32 = 150.;
const HEADER_H: f32 = 26.;

pub fn bind_keys(cx: &mut App) {
    let ws = Some("Workspace");
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-x", SplitRight, ws),
        KeyBinding::new("ctrl-shift-z", SplitDown, ws),
        KeyBinding::new("alt-left", PanelLeft, ws),
        KeyBinding::new("alt-right", PanelRight, ws),
        KeyBinding::new("alt-up", PanelUp, ws),
        KeyBinding::new("alt-down", PanelDown, ws),
    ]);
}

// ---- modelo ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Side,
    Down,
}

/// Qual terminal da tarefa. O agente continua o mesmo quando é reiniciado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabKey {
    Agent,
    Step(StepId),
    Shell(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// A lista de "o que abrir aqui".
    Picker,
    /// Sem `tab_key`: a tela de terminal parado, ou o quadro de um fluxo.
    Terminal { task: i64, tab_key: Option<TabKey> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Split {
    pub axis: Axis,
    /// Esquerda e direita, ou cima e baixo.
    pub sides: [Content; 2],
    pub focus: usize,
}

impl Split {
    pub fn focused(&self) -> Content {
        self.sides[self.focus]
    }

    pub fn other(&self) -> Content {
        self.sides[1 - self.focus]
    }
}

#[derive(Default, Debug)]
pub struct Layout(pub Option<Split>);

impl Layout {
    /// Divide, muda o sentido ou, pedindo o mesmo de novo, desfaz. Quando desfaz,
    /// devolve o que fica na tela.
    pub fn split(&mut self, axis: Axis, current: Content) -> Option<Content> {
        match &mut self.0 {
            None => {
                self.0 = Some(Split { axis, sides: [current, Content::Picker], focus: 1 });
                None
            }
            Some(d) if d.axis == axis => self.undo(),
            Some(d) => {
                d.axis = axis;
                None
            }
        }
    }

    pub fn undo(&mut self) -> Option<Content> {
        let d = self.0.take()?;
        [d.focused(), d.other()].into_iter().find(|c| *c != Content::Picker)
    }

    /// Fecha um dos painéis; devolve o que fica.
    pub fn close(&mut self, side: usize) -> Option<Content> {
        let d = self.0.take()?;
        Some(d.sides[1 - side]).filter(|c| *c != Content::Picker)
    }

    /// Põe o conteúdo no painel em foco. O mesmo terminal não fica nos dois (o PTY tem
    /// um só tamanho): se o outro já o mostrava, os dois trocam.
    pub fn show(&mut self, new: Content) {
        let Some(d) = &mut self.0 else { return };
        if d.other() == new {
            d.sides[1 - d.focus] = d.focused();
        }
        d.sides[d.focus] = new;
    }

    /// Passa o foco; devolve o conteúdo que passa a mandar, se mudou.
    pub fn focus(&mut self, side: usize) -> Option<Content> {
        let d = self.0.as_mut()?;
        if d.focus == side {
            return None;
        }
        d.focus = side;
        Some(d.focused())
    }

    /// Desfaz a divisão se o que um painel mostrava deixou de existir. `Some` diz que
    /// desfez, com o conteúdo que sobrou.
    pub fn check(&mut self, exists: impl Fn(Content) -> bool) -> Option<Option<Content>> {
        let d = self.0?;
        let side = [d.focus, 1 - d.focus].into_iter().find(|l| !exists(d.sides[*l]))?;
        Some(self.close(side).filter(|c| exists(*c)))
    }
}

/// Estado dos painéis no `Workspace`.
pub struct Panels {
    pub layout: Layout,
    /// A pessoa pediu um terminal: ele entra no painel em foco, mesmo que seja a lista.
    pub request: bool,
    /// Parte do primeiro painel.
    ratio: f32,
    /// Sem largura para dois: só o em foco aparece.
    narrow: bool,
    picker_focus: FocusHandle,
    index: usize,
    scroll: ScrollHandle,
}

impl Panels {
    /// Um comando reiniciado continua no mesmo painel.
    pub fn replace_tab(&mut self, old: gpui::EntityId, new: gpui::EntityId) {
        for side in self.layout.0.iter_mut().flat_map(|d| &mut d.sides) {
            if let Content::Terminal { tab_key: Some(TabKey::Shell(id)), .. } = side {
                if *id == old.as_u64() {
                    *id = new.as_u64();
                }
            }
        }
    }

    pub fn new(cx: &App) -> Self {
        Self {
            layout: Layout::default(),
            request: false,
            ratio: 0.5,
            narrow: false,
            picker_focus: cx.focus_handle(),
            index: 0,
            scroll: ScrollHandle::new(),
        }
    }
}

/// O que se arrasta para redimensionar.
struct DividerDrag;

#[derive(Clone, Copy)]
enum Choice {
    Shell,
    Terminal(Content),
}

impl Workspace {
    // ---- consultas ----

    fn key_of(tab: &Tab) -> TabKey {
        match tab.step {
            _ if tab.agent => TabKey::Agent,
            Some(step) => TabKey::Step(step),
            None => TabKey::Shell(tab.view.entity_id().as_u64()),
        }
    }

    fn position(&self, task: i64, tab_key: TabKey) -> Option<usize> {
        self.terminals.get(&task)?.tabs.iter().position(|t| Self::key_of(t) == tab_key)
    }

    fn tab_of(&self, c: Content) -> Option<&Tab> {
        let Content::Terminal { task, tab_key: Some(tab_key) } = c else { return None };
        self.terminals.get(&task)?.tabs.get(self.position(task, tab_key)?)
    }

    fn exists(&self, c: Content) -> bool {
        match c {
            Content::Picker => true,
            Content::Terminal { task, tab_key } => {
                self.task(task).is_some()
                    && tab_key.is_none_or(|a| self.position(task, a).is_some())
            }
        }
    }

    /// O que `active` e a aba da tarefa dizem que está à frente.
    fn current_content(&self) -> Option<Content> {
        let task = self.active?;
        let overview = self.runs.get(&task).is_some_and(|r| r.overview);
        let set = self.terminals.get(&task).filter(|_| !overview);
        let tab_key = set.and_then(|s| s.tabs.get(s.active)).map(Self::key_of);
        Some(Content::Terminal { task, tab_key })
    }

    /// O painel em foco está na lista de escolha: nenhum terminal recebe teclas nem atalhos.
    pub fn picking(&self) -> bool {
        !self.panels.request && self.panels.layout.0.is_some_and(|d| d.focused() == Content::Picker)
    }

    pub fn picker_handle(&self) -> FocusHandle {
        self.panels.picker_focus.clone()
    }

    /// O terminal do outro painel, quando ele está mesmo na tela: conta como visto.
    pub fn visible_beside(&self) -> Option<gpui::EntityId> {
        let d = self.panels.layout.0?;
        if self.panels.narrow || self.page != Page::Task {
            return None;
        }
        Some(self.tab_of(d.other())?.view.entity_id())
    }

    pub fn task_beside(&self) -> Option<i64> {
        self.visible_beside()?;
        match self.panels.layout.0?.other() {
            Content::Terminal { task, .. } => Some(task),
            Content::Picker => None,
        }
    }

    // ---- mudanças ----

    /// Antes de trocar de tarefa: se o outro painel mostra a pedida, é aquele mesmo
    /// terminal que vem, e os painéis trocam.
    pub fn request_task(&mut self, id: i64) {
        self.panels.request = true;
        let Some(d) = self.panels.layout.0 else { return };
        let Content::Terminal { task, tab_key: Some(tab_key) } = d.other() else { return };
        if task == id && self.active != Some(id) {
            if let (Some(at), Some(set)) = (self.position(id, tab_key), self.terminals.get_mut(&id))
            {
                set.active = at;
            }
        }
    }

    /// Faz `active` e a aba refletirem o painel que acaba de ganhar o foco.
    fn activate(&mut self, c: Content, cx: &mut Context<Self>) {
        let Content::Terminal { task, tab_key } = c else { return };
        if self.active != Some(task) {
            self.active = Some(task);
            self.changes = Changes::default();
            self.changes_job = None;
            if self.changes_open {
                self.refresh_changes(cx);
            }
        }
        if let Some(live) = self.runs.get_mut(&task) {
            live.seen = true;
            live.overview = tab_key.is_none();
        }
        let at = tab_key.and_then(|a| self.position(task, a));
        if let (Some(at), Some(set)) = (at, self.terminals.get_mut(&task)) {
            set.active = at;
        }
    }

    fn focus_panel(&mut self, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.panels.layout.0.is_none_or(|d| d.focus == side) {
            return;
        }
        self.panels.request = false;
        if let Some(c) = self.panels.layout.focus(side) {
            self.activate(c, cx);
        }
        self.panels.index = 0;
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        // No quadro de um fluxo, Ctrl Shift Z é refazer.
        if self.page == Page::Flows {
            return;
        }
        let Some(current) = self.current_content() else {
            self.say("Crie um terminal antes de dividir a tela (Ctrl Shift N).", false, cx);
            return;
        };
        self.page = Page::Task;
        let before = self.panels.layout.0.is_some();
        if let Some(leftover) = self.panels.layout.split(axis, current) {
            self.activate(leftover, cx);
        }
        self.panels.request = false;
        if !before {
            self.panels.index = 0;
        }
        self.measure(window);
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn close_panel(&mut self, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = self.panels.layout.close(side) {
            self.activate(c, cx);
        }
        self.panels.request = false;
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn sizes(&self, window: &Window) -> (f32, f32) {
        let screen = window.viewport_size();
        let bar = if self.sidebar_open { self.sidebar_width + 1. } else { 0. };
        let mut width = f32::from(screen.width) - bar;
        if self.changes_open && self.active_task().is_some() {
            width -= self.changes_width.min((width - 299.).max(200.)) + 1.;
        }
        (width, f32::from(screen.height) - super::shell::TOP)
    }

    fn measure(&mut self, window: &Window) {
        let (width, height) = self.sizes(window);
        self.panels.narrow = self.panels.layout.0.is_some_and(|d| match d.axis {
            Axis::Side => width < 2. * MIN_WIDTH + 1.,
            Axis::Down => height < 2. * MIN_HEIGHT + 1.,
        });
    }

    /// Roda antes de desenhar: acerta o modelo com o que aconteceu desde o último quadro
    /// (aba fechada, terminal removido, outra aba escolhida).
    pub fn sync_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = self.panels.request;
        if self.panels.layout.0.is_none() {
            self.panels.request = false;
            return;
        }
        let mut layout = std::mem::take(&mut self.panels.layout);
        let undone = layout.check(|c| self.exists(c));
        self.panels.layout = layout;
        if let Some(leftover) = undone {
            self.panels.request = false;
            if let Some(c) = leftover {
                self.activate(c, cx);
            }
            if self.modal.is_none() && self.renaming.is_none() {
                self.focus_terminal(window, cx);
            }
            return;
        }
        let Some(d) = self.panels.layout.0 else { return };
        if request || d.focused() != Content::Picker {
            if let Some(current) = self.current_content().filter(|a| *a != d.focused()) {
                self.panels.layout.show(current);
            }
        }
        self.panels.request = false;
        // O outro painel estava parado e a tarefa ganhou um terminal.
        if let Some(d) = self.panels.layout.0 {
            if let Content::Terminal { task, tab_key: None } = d.other() {
                let set = self.terminals.get(&task).filter(|_| !self.runs.contains_key(&task));
                let tab_key = set.and_then(|s| s.tabs.get(s.active)).map(Self::key_of);
                let new = Content::Terminal { task, tab_key };
                if tab_key.is_some() && new != d.focused() {
                    if let Some(d) = &mut self.panels.layout.0 {
                        d.sides[1 - d.focus] = new;
                    }
                }
            }
        }
        self.measure(window);
        if window.is_window_active() {
            if let Some(tab) =
                self.visible_beside().and_then(|_| self.tab_of(self.panels.layout.0?.other()))
            {
                let view = tab.view.clone();
                if view.read(cx).status() == Status::Done {
                    cx.defer(move |cx| view.update(cx, |v, cx| v.mark_seen(cx)));
                }
            }
        }
    }

    // ---- escolha ----

    fn choices(&self) -> Vec<(Choice, String, String)> {
        let other = self.panels.layout.0.map(|d| d.other());
        let mut out = vec![];
        if let Some(t) = self.active_task() {
            out.push((Choice::Shell, "Abrir um shell nesta tarefa".into(), t.title.clone()));
        }
        for id in self.ordered_tasks() {
            let Some(task) = self.task(id) else { continue };
            let project = self.project(task.project_id).map_or(String::new(), |p| p.name.clone());
            let tabs_here = self.terminals.get(&id).map_or(&[][..], |s| &s.tabs[..]);
            let mut item = |tab_key: Option<TabKey>, name: &str| {
                let c = Content::Terminal { task: id, tab_key };
                if Some(c) != other {
                    let label = format!("{} · {name}", task.title);
                    out.push((Choice::Terminal(c), label, project.clone()));
                }
            };
            if tabs_here.is_empty() {
                item(None, "parado");
            }
            for tab in tabs_here {
                let name = self.tab_name(task, tab);
                item(Some(Self::key_of(tab)), &name);
            }
        }
        out
    }

    fn pick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(choice) = self.choices().get(i).map(|o| o.0) else { return };
        match choice {
            Choice::Shell => self.open_shell(window, cx),
            Choice::Terminal(c @ Content::Terminal { tab_key: Some(_), .. }) => {
                self.panels.layout.show(c);
                self.activate(c, cx);
                self.panels.request = true;
                self.focus_terminal(window, cx);
            }
            Choice::Terminal(Content::Terminal { task, .. }) => self.select_task(task, window, cx),
            Choice::Terminal(Content::Picker) => {}
        }
        cx.notify();
    }

    fn picker_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        let n = self.choices().len();
        let step = match e.keystroke.key.as_str() {
            "up" => n.saturating_sub(1),
            "down" | "tab" => 1,
            "enter" => {
                cx.stop_propagation();
                return self.pick(self.panels.index, window, cx);
            }
            "escape" => {
                cx.stop_propagation();
                let side = self.panels.layout.0.map_or(1, |d| d.focus);
                return self.close_panel(side, window, cx);
            }
            _ => return,
        };
        if n > 0 {
            self.panels.index = (self.panels.index + step) % n;
            self.panels.scroll.scroll_to_item(self.panels.index);
            cx.notify();
        }
        cx.stop_propagation();
    }

    // ---- tela ----

    /// Atalhos da divisão. As setas só são tomadas do programa quando há para onde ir.
    pub fn listen_panels(&self, d: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        let d = d
            .on_action(cx.listener(|t, _: &SplitRight, w, cx| t.split(Axis::Side, w, cx)))
            .on_action(cx.listener(|t, _: &SplitDown, w, cx| t.split(Axis::Down, w, cx)));
        match self.panels.layout.0.filter(|_| self.page == Page::Task).map(|d| d.axis) {
            Some(Axis::Side) => d
                .on_action(cx.listener(|t, _: &PanelLeft, w, cx| t.focus_panel(0, w, cx)))
                .on_action(cx.listener(|t, _: &PanelRight, w, cx| t.focus_panel(1, w, cx))),
            Some(Axis::Down) => d
                .on_action(cx.listener(|t, _: &PanelUp, w, cx| t.focus_panel(0, w, cx)))
                .on_action(cx.listener(|t, _: &PanelDown, w, cx| t.focus_panel(1, w, cx))),
            None => d,
        }
    }

    pub fn render_panels(&mut self, split: Split, cx: &mut Context<Self>) -> AnyElement {
        let side = split.axis == Axis::Side;
        if self.panels.narrow {
            return self.render_panel(split, split.focus, cx).into_any_element();
        }
        let first = self.render_panel(split, 0, cx);
        let second = self.render_panel(split, 1, cx);
        let part = self.panels.ratio;
        let handle = div()
            .id("divisor-paineis")
            .absolute()
            .when(side, |d| {
                d.top_0().bottom_0().left(px(-3.)).w(px(7.)).cursor(CursorStyle::ResizeLeftRight)
            })
            .when(!side, |d| {
                d.left_0().right_0().top(px(-3.)).h(px(7.)).cursor(CursorStyle::ResizeUpDown)
            })
            .occlude()
            .hover(|s| s.bg(accent().opacity(0.35)))
            .on_drag(DividerDrag, |_, _, _, cx| cx.new(|_| gpui::Empty))
            // Dois cliques voltam ao meio.
            .on_click(cx.listener(|t, e: &gpui::ClickEvent, _, cx| {
                if e.click_count() == 2 {
                    t.panels.ratio = 0.5;
                    cx.notify();
                }
            }));
        div()
            .size_full()
            .flex()
            .when(!side, |d| d.flex_col())
            .on_drag_move(cx.listener(|t, e: &DragMoveEvent<DividerDrag>, _, cx| {
                let Some(d) = t.panels.layout.0 else { return };
                let (at, total, min) = match d.axis {
                    Axis::Side => {
                        (e.event.position.x - e.bounds.left(), e.bounds.size.width, MIN_WIDTH)
                    }
                    Axis::Down => {
                        (e.event.position.y - e.bounds.top(), e.bounds.size.height, MIN_HEIGHT)
                    }
                };
                let min = (min / f32::from(total)).min(0.5);
                t.panels.ratio = (at / total).clamp(min, 1. - min);
                cx.notify();
            }))
            .child(
                div()
                    .flex_none()
                    .min_w_0()
                    .min_h_0()
                    .when(side, |d| d.h_full().w(relative(part)).min_w(px(MIN_WIDTH)))
                    .when(!side, |d| d.w_full().h(relative(part)).min_h(px(MIN_HEIGHT)))
                    .child(first),
            )
            .child(
                div()
                    .flex_none()
                    .bg(line_strong())
                    .when(side, |d| d.w(px(1.)).h_full())
                    .when(!side, |d| d.h(px(1.)).w_full()),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .when(side, |d| d.min_w(px(MIN_WIDTH)))
                    .when(!side, |d| d.min_h(px(MIN_HEIGHT)))
                    .child(second)
                    // Depois dos dois painéis, para ficar por cima deles (e abaixo das janelas).
                    .child(handle),
            )
            .into_any_element()
    }

    fn render_panel(
        &mut self,
        split: Split,
        side: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = split.sides[side];
        let focused = split.focus == side;
        let (name, mark) = match c {
            Content::Picker => (SharedString::from("Novo painel"), None),
            Content::Terminal { task, .. } => {
                let task = self.task(task);
                let id = task.map(|t| t.id);
                let title = task.map_or(String::new(), |t| t.title.clone());
                let tab_key = self.tab_of(c).map(|tab| {
                    let name = task.map_or(tab.label.clone(), |t| self.tab_name(t, tab));
                    let view = tab.view.read(cx);
                    (name, view.status(), origin_label(view.origin()))
                });
                match tab_key {
                    Some((tab_key, s, said)) => {
                        (format!("{title} · {tab_key}").into(), Some((Some(s), said)))
                    }
                    None => {
                        // O quadro de um fluxo não é um terminal, mas tem estado.
                        let status = id.and_then(|id| self.runs.get(&id)).map(|l| l.status());
                        (title.into(), Some((status, status_label(status))))
                    }
                }
            }
        };
        let body = match c {
            Content::Picker => self.render_picker(focused, cx),
            Content::Terminal { task, tab_key } => {
                if tab_key.is_none() && self.runs.contains_key(&task) {
                    self.render_flow_overview(task, cx)
                } else {
                    let tab = self.tab_of(c);
                    self.render_terminal(task, tab, focused, cx)
                }
            }
        };
        let header = div()
            .flex_none()
            .h(px(HEADER_H))
            .pl(px(12.))
            .pr(px(2.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(line())
            .text_size(px(12.))
            .text_color(if focused { text() } else { faint() })
            .when(focused, |d| d.bg(raised()))
            // A marca do foco: um traço claro antes do nome.
            .child(
                div()
                    .flex_none()
                    .w(px(2.))
                    .h(px(12.))
                    .rounded_full()
                    .when(focused, |d| d.bg(accent())),
            )
            .children(mark.map(|(status, said)| {
                div().id("estado-do-painel").tooltip(tip(said)).child(status_mark(status))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(focused, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(name),
            )
            .when(self.panels.narrow, |d| {
                d.child(div().flex_none().text_color(faint()).child(match split.axis {
                    Axis::Side if side == 0 => "Alt → outro painel",
                    Axis::Side => "Alt ← outro painel",
                    Axis::Down if side == 0 => "Alt ↓ outro painel",
                    Axis::Down => "Alt ↑ outro painel",
                }))
            })
            .child(
                icon_button(
                    "fechar-painel",
                    IconName::Close,
                    "Fechar painel",
                    cx.listener(move |t, _, w, cx| t.close_panel(side, w, cx)),
                )
                .size(px(22.)),
            );
        div()
            .id(("painel", side))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(move |t, _, w, cx| t.focus_panel(side, w, cx)))
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }

    fn render_picker(&self, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let choices = self.choices();
        let alone = choices.len() <= 1;
        let lines = choices.into_iter().enumerate().map(|(i, (choice, label, tip))| {
            let marked = focused && i == self.panels.index;
            let icon = match choice {
                Choice::Shell => {
                    Icon::new(IconName::Plus).size(px(14.)).text_color(muted()).into_any_element()
                }
                Choice::Terminal(c) => {
                    let common = matches!(c, Content::Terminal { task, .. }
                        if self.task(task).is_some_and(|t| t.harness == harness::TERMINAL));
                    match self.tab_of(c) {
                        Some(tab) => {
                            let view = tab.view.read(cx);
                            div()
                                .id("estado-da-opcao")
                                .tooltip(super::widgets::tip(origin_label(view.origin())))
                                .child(status_mark(Some(view.status())))
                                .into_any_element()
                        }
                        None if common => Icon::new(Lucide::SquareTerminal)
                            .size(px(14.))
                            .text_color(faint())
                            .into_any_element(),
                        None => status_mark(None).into_any_element(),
                    }
                }
            };
            div()
                .id(("opcao", i))
                .flex_none()
                .h(px(34.))
                .px(px(10.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(13.))
                .cursor_pointer()
                .when(marked, |d| d.bg(selected()))
                .when(!marked, |d| d.hover(|s| s.bg(hover())))
                .child(div().w(px(16.)).flex_none().flex().justify_center().child(icon))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(120.))
                        .truncate()
                        .text_size(px(12.))
                        .text_color(faint())
                        .child(tip),
                )
                .on_click(cx.listener(move |t, _, w, cx| t.pick(i, w, cx)))
        });
        div()
            .size_full()
            .bg(base())
            .when(focused, |d| {
                d.track_focus(&self.panels.picker_focus).on_key_down(cx.listener(Self::picker_key))
            })
            .flex()
            .flex_col()
            .items_center()
            .px(px(12.))
            .py(px(16.))
            .child(
                div()
                    .w_full()
                    .max_w(px(440.))
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .px(px(10.))
                            .text_size(px(12.))
                            .text_color(faint())
                            .child("O que mostrar aqui? ↑ ↓ e Enter, Esc desiste."),
                    )
                    .child(
                        div()
                            .id("opcoes")
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.panels.scroll)
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(lines),
                    )
                    .when(alone, |d| {
                        d.child(
                            div()
                                .px(px(10.))
                                .text_size(px(12.5))
                                .text_color(muted())
                                .child("Não há outro terminal. Ctrl Shift N cria um."),
                        )
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(task: i64, tab_key: TabKey) -> Content {
        Content::Terminal { task, tab_key: Some(tab_key) }
    }

    fn side(a: Content, b: Content, focus: usize) -> Layout {
        Layout(Some(Split { axis: Axis::Side, sides: [a, b], focus }))
    }

    #[test]
    fn dividing_again_undoes_and_the_other_way_turns() {
        let a = t(1, TabKey::Agent);
        let mut m = Layout::default();
        assert_eq!(m.split(Axis::Side, a), None);
        assert_eq!(m.0.unwrap().focused(), Content::Picker);
        assert_eq!(m.split(Axis::Down, a), None);
        assert_eq!(m.0.unwrap().axis, Axis::Down);
        assert_eq!(m.split(Axis::Down, a), Some(a), "a escolha não sobra");
        assert!(m.0.is_none());
    }

    #[test]
    fn the_same_terminal_swaps_instead_of_doubling() {
        let (a, b, c) = (t(1, TabKey::Agent), t(1, TabKey::Shell(7)), t(2, TabKey::Agent));
        let mut m = side(a, b, 0);
        m.show(b);
        assert_eq!(m.0.unwrap().sides, [b, a]);
        m.show(c);
        assert_eq!(m.0.unwrap().sides, [c, a]);
        // Escolhendo o que o outro mostra, a lista muda de lado.
        let mut m = side(a, Content::Picker, 1);
        m.show(a);
        assert_eq!(m.0.unwrap().sides, [Content::Picker, a]);
    }

    #[test]
    fn focus_moves_only_when_it_changes() {
        let (a, b) = (t(1, TabKey::Agent), t(2, TabKey::Agent));
        let mut m = side(a, b, 0);
        assert_eq!(m.focus(0), None);
        assert_eq!(m.focus(1), Some(b));
        assert_eq!(m.0.unwrap().other(), a);
    }

    #[test]
    fn losing_a_panel_keeps_the_other() {
        let (a, b) = (t(1, TabKey::Agent), t(2, TabKey::Shell(3)));
        assert_eq!(side(a, b, 0).check(|_| true), None);
        assert_eq!(side(a, b, 0).check(|c| c != a), Some(Some(b)));
        assert_eq!(side(a, b, 0).check(|c| c != b), Some(Some(a)));
        assert_eq!(side(a, b, 0).check(|_| false), Some(None));
        assert_eq!(side(a, Content::Picker, 1).close(1), Some(a));
        assert_eq!(side(a, Content::Picker, 1).close(0), None);
    }
}
