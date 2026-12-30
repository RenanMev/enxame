//! O que pede a atenção da pessoa, sem abrir o terminal: responder pela barra
//! lateral, a fila de pedidos e há quanto tempo cada agente está como está.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use gpui::{
    actions, div, prelude::*, px, AnyElement, App, ClickEvent, Context, Entity, EntityId,
    FontWeight, KeyBinding, MouseButton, SharedString, Stateful, Subscription, SystemNotification,
    Task as Job, Window,
};
use gpui_component::{
    input::{Escape, InputEvent, Textarea, TextareaState},
    Icon, IconName,
};
use gpui_kit_assets::IconName as Lucide;

use super::{theme::*, widgets::*, workspace::*};
use crate::{
    control::{rules, State},
    flow::engine::Progress,
    harness,
    queue::{Next, Queue, Request, Signals},
    store::Task,
    term::{
        question::{self, Question, Reply},
        Delivery, Event, Status, TerminalView,
    },
    waiting::{Item, Kind, Place, Turn},
};

actions!(attention, [ToggleQueue]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("ctrl-shift-l", ToggleQueue, Some("Workspace"))]);
}

/// Quanto esperar a colagem aparecer no campo do agente.
const LANDING: Duration = Duration::from_secs(3);
const TICK: Duration = Duration::from_secs(15);
const STALE: Duration = Duration::from_secs(5 * 60);

/// Alturas fixas do bloco da pergunta: o recolher da seção precisa da soma.
const LINE_H: f32 = 18.;
const BUTTON_H: f32 = 24.;
const GAP: f32 = 2.;
const PADDING: f32 = 6.;

/// Por que chamar a pessoa pela notificação do sistema. Só frases fixas: ela aparece fora do
/// app, até na tela bloqueada, e o que o agente escreveu fica no terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    Question,
    Ended,
    StepQuestion,
    StepDecision,
    StepFailure,
    FlowEnded,
}

impl Alert {
    fn text(self) -> &'static str {
        match self {
            Self::Question => "O terminal está esperando uma resposta.",
            Self::Ended => "O terminal parou de escrever. Pode ter terminado.",
            Self::StepQuestion => "Uma etapa do fluxo está esperando uma resposta.",
            Self::StepDecision => "Uma etapa do fluxo precisa de uma decisão sua.",
            Self::StepFailure => "Uma etapa do fluxo parou e precisa de você.",
            Self::FlowEnded => "O fluxo terminou.",
        }
    }
}

/// De que terminal veio a notificação. A aba falta quando o assunto é a tarefa inteira.
fn tag(task: i64, tab: Option<u64>) -> String {
    tab.map_or_else(|| format!("tarefa-{task}"), |tab| format!("tarefa-{task}-aba-{tab}"))
}

fn read_tag(tag: &str) -> Option<(i64, Option<u64>)> {
    let rest = tag.strip_prefix("tarefa-")?;
    match rest.split_once("-aba-") {
        Some((task, tab)) => Some((task.parse().ok()?, Some(tab.parse().ok()?))),
        None => Some((rest.parse().ok()?, None)),
    }
}

struct Field {
    input: Entity<TextareaState>,
    _sub: Subscription,
}

#[derive(Default)]
pub struct Attention {
    /// O que o salto já percorreu e o que a pessoa adiou.
    turn: Turn,
    /// Eventos que já viraram notificação: cada um avisa uma vez.
    told: HashSet<u64>,
    /// Desde quando cada tarefa está no estado atual.
    since: HashMap<i64, (Status, Instant)>,
    /// Quando cada terminal de agente apareceu.
    opened_at: HashMap<EntityId, Instant>,
    queues: HashMap<i64, Queue>,
    fields: HashMap<i64, Field>,
    expanded: HashSet<i64>,
    /// Menus de setas com a escolha a caminho: um segundo clique não anda junto.
    moving: HashSet<i64>,
    /// Pedidos de outro agente colados, à espera de aparecerem no campo.
    landing: HashMap<i64, Request>,
    in_front: bool,
    /// Só existe com algo ativo e a janela à frente.
    clock: Option<Job<()>>,
    /// Acorda a fila quando falta só o tempo passar.
    alarm: Option<Job<()>>,
}

impl Workspace {
    pub fn start_attention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.store.queued() {
            Ok(rows) => {
                for (task, id, text) in rows {
                    let queue = self.attention.queues.entry(task).or_default();
                    // Nada sai depois de reabrir sem a pessoa mandar.
                    queue.paused = true;
                    queue.items.push(Request { id, text });
                }
            }
            Err(e) => self.say(format!("Não li a fila de pedidos: {e:#}"), true, cx),
        }
        self.attention.in_front = window.is_window_active();
        cx.observe_window_activation(window, |this, window, cx| {
            this.attention.in_front = window.is_window_active();
            cx.notify();
        })
        .detach();
        cx.observe_self(|this, cx| this.review_attention(cx)).detach();
    }

    /// Arquivar fecha o agente: os pedidos ficam, e só saem quando a pessoa retomar.
    pub fn pause_queue(&mut self, task: i64) {
        if let Some(queue) = self.attention.queues.get_mut(&task) {
            queue.paused = true;
        }
    }

    fn agent_view(&self, task: i64) -> Option<Entity<TerminalView>> {
        Some(self.terminals.get(&task)?.tabs.iter().find(|t| t.agent)?.view.clone())
    }

    /// Como o terminal está para quem espera por ele, contando a fila.
    pub fn control_state(&self, task: i64, cx: &App) -> State {
        if self.runs.get(&task).is_some_and(|l| l.run.progress == Progress::Finished) {
            return State::Ready;
        }
        let now = Instant::now();
        let open_for = self
            .agent_view(task)
            .and_then(|v| self.attention.opened_at.get(&v.entity_id()))
            .map(|t| now.duration_since(*t));
        let mut status = self.status(task, cx);
        if self.attention.landing.contains_key(&task) && !matches!(status, Some(Status::Exited(_)))
        {
            return State::Working;
        }
        // Mexer nas setas tira o estado de pergunta, com o menu ainda aberto.
        if matches!(status, Some(Status::Idle | Status::Done))
            && self.agent_view(task).is_some_and(|v| v.read(cx).asking())
        {
            status = Some(Status::NeedsReply);
        }
        rules::state(status, self.attention.queues.get(&task), open_for, now)
    }

    /// A posição de um pedido igual que ainda não saiu. Quem não recebeu a resposta a
    /// tempo repete o comando, e o agente não deve fazer o trabalho duas vezes.
    pub fn already_queued(&self, task: i64, text: &str, cx: &App) -> Option<(usize, bool)> {
        let queue = self.attention.queues.get(&task)?;
        let at = queue.items.iter().position(|p| p.text == text)?;
        Some((at + 1, queue.paused || !self.is_running(task, cx)))
    }

    /// A aba de um agente encerrado continua aberta, mostrando o fim.
    fn is_running(&self, task: i64, cx: &App) -> bool {
        !matches!(self.status(task, cx), None | Some(Status::Exited(_)))
    }

    pub fn waiting_in_queue(&self, task: i64) -> usize {
        self.attention.queues.get(&task).map_or(0, |q| q.items.len())
    }

    /// Põe no fim da fila um pedido que não veio do campo. Diz a posição e se está pausada.
    pub fn enqueue(&mut self, task: i64, text: String, cx: &App) -> anyhow::Result<(usize, bool)> {
        let id = self.store.enqueue(task, &text)?;
        let open = self.is_running(task, cx);
        let queue = self.attention.queues.entry(task).or_default();
        queue.items.push(Request { id, text });
        queue.paused |= !open;
        Ok((queue.items.len(), queue.paused))
    }

    /// Tira da fila um pedido com este texto, se ele ainda não começou a sair.
    pub fn drop_queued(&mut self, task: i64, text: &str, cx: &mut Context<Self>) {
        if self.attention.landing.contains_key(&task) {
            return;
        }
        let Some(queue) = self.attention.queues.get_mut(&task) else { return };
        let Some(at) = queue.items.iter().position(|p| p.text == text) else { return };
        if self.store.dequeue(queue.items[at].id).is_ok() {
            queue.items.remove(at);
            cx.notify();
        }
    }

    pub fn takes_queue(&self, task: i64) -> bool {
        self.task(task)
            .is_some_and(|t| t.harness != harness::TERMINAL && t.harness != harness::FLOW)
    }

    /// Há quanto o agente não escreve nada; num fluxo, vale o terminal mais recente.
    fn quiet_of(&self, task: i64, cx: &App) -> Option<Duration> {
        let tabs = &self.terminals.get(&task)?.tabs;
        tabs.iter()
            .filter(|t| t.agent || t.step.is_some())
            .map(|t| t.view.read(cx).quiet_for())
            .min()
    }

    /// Roda a cada mudança do app: anota os estados, move as filas e acerta os relógios.
    fn review_attention(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut active = false;
        let ids: Vec<i64> = self.tasks.iter().map(|t| t.id).collect();
        for &id in &ids {
            let status = self.status(id, cx);
            active |= matches!(status, Some(Status::Working | Status::NeedsReply | Status::Done));
            match status {
                Some(s) if self.attention.since.get(&id).is_none_or(|(before, _)| *before != s) => {
                    self.attention.since.insert(id, (s, now));
                }
                Some(_) => {}
                None => {
                    self.attention.since.remove(&id);
                }
            }
            if let Some(view) = self.agent_view(id) {
                self.attention.opened_at.entry(view.entity_id()).or_insert(now);
            }
        }
        // A fila de um terminal arquivado espera por ele, pausada, com o que estava sendo escrito.
        self.attention.queues.retain(|id, _| ids.contains(id) || self.archive.has(*id));
        self.attention.fields.retain(|id, _| ids.contains(id) || self.archive.has(*id));

        let mut upcoming: Option<Duration> = None;
        for id in self.attention.queues.keys().copied().collect::<Vec<_>>() {
            if self.attention.landing.contains_key(&id) {
                continue;
            }
            let view = self.agent_view(id);
            let signals = Signals {
                status: view.as_ref().map(|v| v.read(cx).status()),
                quiet: view.as_ref().map_or(Duration::ZERO, |v| v.read(cx).quiet_for()),
                open_for: view
                    .as_ref()
                    .and_then(|v| self.attention.opened_at.get(&v.entity_id()))
                    .map_or(Duration::ZERO, |t| now.duration_since(*t)),
            };
            let Some(queue) = self.attention.queues.get_mut(&id) else { continue };
            let paused = queue.paused;
            let step = queue.step(now, signals);
            if queue.paused != paused {
                cx.notify();
            }
            match (step, view) {
                (Next::Wait(t), _) => upcoming = Some(upcoming.map_or(t, |p| p.min(t))),
                (Next::Send(p), Some(view)) => self.send_queued(id, &p, &view, cx),
                _ => {}
            }
        }
        self.attention.alarm = upcoming.map(|t| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(t + Duration::from_millis(100)).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
        });

        if !(active && self.attention.in_front) {
            self.attention.clock = None;
        } else if self.attention.clock.is_none() {
            self.attention.clock = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }));
        }
    }

    // ---- quem espera ----

    /// Tudo que espera a pessoa, na ordem da barra lateral. O salto e o contador usam esta
    /// mesma lista. Abas de shell e de comando não entram.
    pub fn waiting_items(&self, cx: &App) -> Vec<Item> {
        self.ordered_tasks().into_iter().flat_map(|id| self.waits_in(id, cx)).collect()
    }

    fn waits_in(&self, task: i64, cx: &App) -> Vec<Item> {
        if self.runs.contains_key(&task) {
            return self.run_waits(task, cx);
        }
        let item = self.agent_view(task).and_then(|view| {
            let terminal = view.read(cx);
            let kind = match terminal.status() {
                Status::NeedsReply => Kind::Question,
                Status::Exited(_) => Kind::Failure,
                Status::Done => Kind::Ready,
                Status::Idle | Status::Working => return None,
            };
            let place = Place::Tab { task, tab: view.entity_id().as_u64() };
            Some(Item { place, kind, event: terminal.event()? })
        });
        item.into_iter().collect()
    }

    /// O que a pessoa tem à frente, no painel em foco.
    fn front_place(&self) -> Option<Place> {
        let task = self.active.filter(|_| self.page == Page::Task && !self.picking())?;
        if let Some(tab) = self.active_tab() {
            return Some(Place::Tab { task, tab: tab.view.entity_id().as_u64() });
        }
        let live = self.runs.get(&task)?;
        let step = live.selected.or_else(|| live.run.needs().next().map(|(id, _)| id));
        Some(match step.filter(|_| live.run.progress == Progress::Running) {
            Some(step) => Place::Step { task, step },
            None => Place::Flow { task },
        })
    }

    /// Quantos pedidos, fora os que estão à vista e os adiados, esperam a pessoa.
    pub fn waiting(&self, cx: &App) -> usize {
        let front = self.front_place();
        let beside = self.visible_beside().map(|v| v.as_u64());
        let shown = |place: Place| {
            Some(place) == front || matches!(place, Place::Tab { tab, .. } if Some(tab) == beside)
        };
        let turn = &self.attention.turn;
        let items = self.waiting_items(cx);
        items.iter().filter(|i| !shown(i.place) && !turn.is_deferred(i.event)).count()
    }

    /// Pula para o próximo que espera a pessoa: perguntas, depois falhas, depois quem terminou.
    pub fn next_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.waiting_items(cx);
        let front = self.front_place();
        match self.attention.turn.next(&items, front) {
            Some(next) => self.open_place(next.place, window, cx),
            None if items.is_empty() => self.say("Nenhum terminal está esperando você.", false, cx),
            None if items.iter().any(|i| self.attention.turn.is_deferred(i.event)) => {
                self.say("Só resta o que você adiou. Continua em Ativos.", false, cx)
            }
            None => self.say("Só o que está à frente espera você.", false, cx),
        }
    }

    fn open_place(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let task = place.task();
        self.select_task(task, window, cx);
        if let Place::Tab { tab, .. } = place {
            let at = self
                .terminals
                .get(&task)
                .and_then(|set| set.tabs.iter().position(|t| t.view.entity_id().as_u64() == tab));
            if let Some(at) = at {
                self.select_tab(at, window, cx);
            }
            return;
        }
        if let (Place::Step { step, .. }, Some(live)) = (place, self.runs.get_mut(&task)) {
            live.selected = Some(step);
        }
        self.show_overview(window, cx);
    }

    /// Avisa pelo sistema, com a janela longe, e uma vez só para cada evento.
    pub fn notify_person(
        &mut self,
        task: i64,
        tab: Option<u64>,
        event: Event,
        alert: Alert,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.is_window_active() || !self.attention.told.insert(event.id) {
            return;
        }
        let title = self.task(task).map(|t| t.title.clone()).unwrap_or_default();
        cx.show_system_notification(SystemNotification {
            tag: tag(task, tab).into(),
            title: title.into(),
            body: alert.text().into(),
            actions: vec![],
        });
        window.request_attention();
    }

    /// Clicar na notificação leva à aba que chamou ou, se ela já fechou, à tarefa.
    pub fn follow_notification(&mut self, from: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((task, tab)) = read_tag(from) else { return };
        let Some(title) = self.task(task).map(|t| t.title.clone()) else { return };
        // O que a pessoa estava preenchendo não se perde.
        if self.modal.is_some() {
            self.say(format!("“{title}” chamou você."), false, cx);
            return;
        }
        let open = tab.filter(|tab| {
            let mut tabs = self.terminals.get(&task).into_iter().flat_map(|set| &set.tabs);
            tabs.any(|t| t.view.entity_id().as_u64() == *tab)
        });
        match open {
            Some(tab) => self.open_place(Place::Tab { task, tab }, window, cx),
            None if self.runs.contains_key(&task) => {
                self.open_place(Place::Flow { task }, window, cx)
            }
            None => self.select_task(task, window, cx),
        }
    }

    // ---- responder ----

    fn answer_question(
        &mut self,
        task: i64,
        drawn: &Question,
        choice: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.agent_view(task) else { return };
        let terminal = view.read(cx);
        let current = (terminal.status() == Status::NeedsReply)
            .then(|| question::read(&terminal.text(0)))
            .flatten();
        let Some(current) = current.filter(|p| p == drawn) else {
            self.say("A pergunta mudou na tela. Nada foi enviado.", false, cx);
            return;
        };
        let Some(reply) = current.choices.get(choice).map(|o| o.reply) else { return };
        match reply {
            Reply::Key(t) => view.update(cx, |v, cx| v.answer(t.as_bytes().to_vec(), cx)),
            Reply::Line(t) => {
                if terminal.has_draft() {
                    self.say("Há texto digitado no terminal. Responda por lá.", false, cx);
                    return;
                }
                view.update(cx, |v, cx| v.answer(format!("{t}\r").into_bytes(), cx));
            }
            Reply::Arrows(target) => {
                if self.attention.moving.insert(task) {
                    self.walk_menu(task, view, current, target, cx);
                }
            }
        }
        cx.notify();
    }

    /// Uma seta de cada vez, e Enter só depois de ver a marca na opção certa.
    fn walk_menu(
        &mut self,
        task: i64,
        view: Entity<TerminalView>,
        question: Question,
        target: usize,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let pause = Duration::from_millis(60);
            for _ in 0..question.marked.abs_diff(target) {
                view.update(cx, |v, _| v.arrow(target > question.marked));
                cx.background_executor().timer(pause).await;
            }
            cx.background_executor().timer(pause * 3).await;
            this.update(cx, |this, cx| {
                this.attention.moving.remove(&task);
                let now = question::read(&view.read(cx).text(0));
                if now.is_some_and(|p| p == question && p.marked == target) {
                    view.update(cx, |v, cx| v.answer(b"\r".to_vec(), cx));
                } else {
                    this.say("Não consegui marcar a opção. Responda no terminal.", true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Num terminal com várias abas, vai direto à que perguntou.
    fn open_question(&mut self, task: i64, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.waits_in(task, cx).into_iter().min_by_key(|i| (i.kind, i.event.since));
        match first {
            Some(item) => self.open_place(item.place, window, cx),
            None => self.select_task(task, window, cx),
        }
    }

    /// A linha de “Ativos” e, se o agente perguntou, o bloco embaixo. Devolve a altura a mais.
    pub fn render_active_item(
        &self,
        task: &Task,
        row: AnyElement,
        cx: &mut Context<Self>,
    ) -> (AnyElement, f32) {
        let id = task.id;
        if self.status(id, cx) != Some(Status::NeedsReply) {
            return (row, 0.);
        }
        let in_flow = self.runs.contains_key(&id);
        let screen = self.agent_view(id).filter(|_| !in_flow).map(|v| v.read(cx).text(0));
        let shown = screen.as_deref().and_then(question::read);
        let text: SharedString = match (&shown, &screen) {
            (Some(p), _) => p.text.clone().into(),
            (None, Some(t)) => question::summary(t)
                .unwrap_or_else(|| "O agente espera uma resposta.".into())
                .into(),
            (None, None) => "O fluxo precisa de você.".into(),
        };
        let detail = shown.as_ref().and_then(|p| p.detail.clone());
        let tip: SharedString = match &detail {
            Some(d) => format!("{text}\n{d}").into(),
            None => text.clone(),
        };
        let mut height = LINE_H + PADDING;
        let open = small_button(("abrir", id as u64), "Abrir")
            .debug_selector(|| format!("abrir-{id}"))
            .h(px(LINE_H))
            .px(px(6.))
            .bg(gpui::transparent_black())
            .text_color(muted())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_question(id, window, cx)
            }));
        // O que apareceu depois deste desenho não entra no adiamento.
        let events: Vec<_> = self.waits_in(id, cx).into_iter().map(|i| i.event).collect();
        let deferred = events.iter().all(|e| self.attention.turn.is_deferred(*e));
        let defer = (!events.is_empty()).then(|| {
            if deferred {
                let said = div().flex_none().text_size(px(11.)).text_color(faint());
                return said.child("adiado").into_any_element();
            }
            small_button(("adiar", id as u64), "Adiar")
                .debug_selector(|| format!("adiar-{id}"))
                .h(px(LINE_H))
                .px(px(6.))
                .bg(gpui::transparent_black())
                .text_color(muted())
                .tooltip(super::widgets::tip("Tirar do Ctrl Shift J até haver um pedido novo"))
                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    // Pelo teclado, o foco está no botão que vai sumir.
                    if matches!(e, ClickEvent::Keyboard(_)) {
                        this.focus_terminal(window, cx);
                    }
                    events.iter().for_each(|e| this.attention.turn.defer(*e));
                    cx.notify();
                }))
                .into_any_element()
        });
        let header = div()
            .h(px(LINE_H))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .id(("pergunta", id as u64))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(if deferred { muted() } else { coral() })
                    .tooltip(plain_tip(tip))
                    .child(text),
            )
            .children(defer)
            .child(open);
        let mut block = div()
            .mx(px(8.))
            .pl(px(28.))
            .pr(px(4.))
            .pb(px(PADDING))
            .flex()
            .flex_col()
            .gap(px(GAP))
            .child(header);
        if let Some(d) = detail {
            height += LINE_H + GAP;
            block = block.child(
                div()
                    .h(px(LINE_H))
                    .truncate()
                    .font_family(MONO)
                    .text_size(px(11.))
                    .text_color(faint())
                    .child(d),
            );
        }
        if let Some(p) = shown.filter(|p| !p.choices.is_empty()) {
            // Sim e Não cabem lado a lado; rótulos de menu ganham uma linha cada.
            let short =
                p.choices.iter().all(|o| o.label.chars().count() <= 4) && p.choices.len() <= 3;
            let lines = if short { 1 } else { p.choices.len() };
            height += lines as f32 * (BUTTON_H + GAP);
            let buttons = p.choices.iter().enumerate().map(|(i, o)| {
                let drawn = p.clone();
                let number = match o.reply {
                    Reply::Key(t) if !short => Some(t),
                    _ => None,
                };
                small_button(("opcao", id as u64 * 16 + i as u64), "")
                    .when(short, |d| d.min_w(px(44.)).justify_center())
                    .when(!short, |d| d.w_full().tooltip(plain_tip(o.full.clone())))
                    .children(number.map(|n| div().flex_none().text_color(faint()).child(n)))
                    .child(div().min_w_0().truncate().child(o.label.clone()))
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        // Pelo teclado, o foco está no botão que vai sumir.
                        if matches!(e, ClickEvent::Keyboard(_)) {
                            this.focus_terminal(window, cx);
                        }
                        this.answer_question(id, &drawn, i, cx)
                    }))
            });
            block = block.child(
                div()
                    .flex()
                    .gap(px(if short { 6. } else { GAP }))
                    .when(!short, |d| d.flex_col())
                    .children(buttons),
            );
        }
        (div().flex_none().child(row).child(block).into_any_element(), height)
    }

    /// Ao lado do nome: tempo no estado (só em “Ativos”) e quantos pedidos esperam.
    pub fn render_row_badges(
        &self,
        id: i64,
        in_active: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = vec![];
        if let Some((status, since)) = self.attention.since.get(&id).filter(|_| in_active) {
            let idle = (*status == Status::Working)
                .then(|| self.quiet_of(id, cx))
                .flatten()
                .filter(|q| *q >= STALE);
            // A cor do ponto não basta: o que pede atenção vem escrito.
            let word = if self.runs.contains_key(&id) {
                matches!(status, Status::NeedsReply | Status::Done)
                    .then(|| status_label(Some(*status)).to_string())
            } else {
                origin_badge(self.origin(id, cx), self.sidebar_width < 250.).map(String::from)
            };
            let time = elapsed(since.elapsed());
            let (text, color) = match (idle, word) {
                (Some(q), _) => (format!("parado há {}", elapsed(q)), coral()),
                (None, Some(word)) => (format!("{word} · {time}"), muted()),
                (None, None) => (time, faint()),
            };
            out.push(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(color)
                    .child(text)
                    .into_any_element(),
            );
        }
        if let Some(queue) = self.attention.queues.get(&id).filter(|f| !f.items.is_empty()) {
            let n = queue.items.len();
            let paused = if queue.paused { ", pausada" } else { "" };
            out.push(
                div()
                    .id(("na-fila", id as u64))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .text_size(px(11.))
                    .text_color(muted())
                    .tooltip(tip(format!("{n} na fila{paused}")))
                    .child(Icon::new(Lucide::ListOrdered).size(px(11.)))
                    .child(n.to_string())
                    .into_any_element(),
            );
        }
        out
    }

    // ---- fila ----

    fn send_queued(
        &mut self,
        task: i64,
        request: &Request,
        view: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) {
        if self.attention.landing.contains_key(&task) {
            return;
        }
        if rules::is_signed(&request.text) {
            self.land(task, request, view, cx);
        } else {
            self.send_as_person(task, request, view, cx);
        }
    }

    fn send_as_person(
        &mut self,
        task: i64,
        request: &Request,
        view: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) {
        let result = view.update(cx, |v, cx| v.deliver(&request.text, false, cx));
        self.note_delivery(task, request.id, result, cx);
    }

    /// O pedido de outro agente nunca pode responder uma pergunta. Cola a assinatura, sem
    /// quebra de linha, que um menu tomaria por Enter; vendo-a no campo, cola o resto; e só
    /// vendo o fim dele dá o Enter.
    fn land(
        &mut self,
        task: i64,
        request: &Request,
        view: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) {
        if !view.read(cx).takes_paste() {
            return self.not_landed(task, request, Delivery::Unseen, cx);
        }
        let (head, rest) = request.text.split_once('\n').unwrap_or((&request.text, ""));
        let mut rest = Some(rest.to_string()).filter(|r| !r.is_empty());
        let mut pasted = match view.update(cx, |v, cx| v.paste_for_app(head, false, cx)) {
            Ok(p) => p,
            Err(refusal) => return self.note_delivery(task, request.id, refusal, cx),
        };
        self.attention.landing.insert(task, request.clone());
        let (request, view) = (request.clone(), view.clone());
        cx.spawn(async move |this, cx| {
            let mut start = Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let done = this.update(cx, |this, cx| {
                    let seen = if this.still_wanted(task, &request, &view) {
                        view.read(cx).landed(&pasted)
                    } else {
                        Some(Delivery::Draft)
                    };
                    let result = match (seen, rest.take()) {
                        (Some(Delivery::Sent), Some(rest)) => {
                            view.update(cx, |v, _| v.paste_rest(&mut pasted, &rest));
                            start = Instant::now();
                            return false;
                        }
                        (Some(Delivery::Sent), None) => view.update(cx, |v, cx| v.press_enter(cx)),
                        (Some(refusal), _) => refusal,
                        (None, _) if start.elapsed() > LANDING => Delivery::Unseen,
                        (None, back) => {
                            rest = back;
                            return false;
                        }
                    };
                    this.attention.landing.remove(&task);
                    if result == Delivery::Sent {
                        this.note_delivery(task, request.id, result, cx);
                    } else {
                        this.not_landed(task, &request, result, cx);
                    }
                    cx.notify();
                    true
                });
                if !matches!(done, Ok(false)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Enquanto o texto chegava, a pessoa pode ter apagado, editado ou pausado o pedido, ou
    /// fechado o agente.
    fn still_wanted(&self, task: i64, request: &Request, view: &Entity<TerminalView>) -> bool {
        self.agent_view(task).as_ref() == Some(view)
            && self.attention.queues.get(&task).is_some_and(|q| {
                !q.paused && q.held != Some(request.id) && q.items.contains(request)
            })
    }

    fn not_landed(&mut self, task: i64, request: &Request, why: Delivery, cx: &mut Context<Self>) {
        // Tentar de novo sozinho poderia repetir o que ficou colado.
        self.pause_queue(task);
        let queued = self.attention.queues.get(&task).is_some_and(|q| q.items.contains(request));
        if queued {
            self.note_delivery(task, request.id, why, cx);
        }
        self.say(
            "Não confirmei a entrega do pedido de outro agente. Se ele já chegou, apague-o da \
             fila; senão, limpe o campo do agente e envie de novo.",
            true,
            cx,
        );
    }

    fn note_delivery(&mut self, task: i64, id: i64, result: Delivery, cx: &mut Context<Self>) {
        let Some(queue) = self.attention.queues.get_mut(&task) else { return };
        let changed = queue.refusal != Some(result);
        queue.result(id, result, Instant::now());
        if result == Delivery::Sent {
            if let Err(e) = self.store.dequeue(id) {
                self.say(format!("Enviei, mas não tirei da fila gravada: {e:#}"), true, cx);
            }
        }
        // Só avisa a tela quando algo mudou: esta função roda de novo a cada aviso.
        if result == Delivery::Sent || changed {
            cx.notify();
        }
    }

    fn focus_queue_field(&self, task: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = self.attention.fields.get(&task) {
            c.input.update(cx, |i, cx| i.focus(window, cx));
        }
    }

    fn send_now(&mut self, task: i64, id: i64, cx: &mut Context<Self>) {
        let request =
            self.attention.queues.get(&task).and_then(|f| f.items.iter().find(|p| p.id == id));
        let Some(request) = request.cloned() else { return };
        let Some(view) = self.agent_view(task) else {
            self.say("Abra o agente antes de enviar.", false, cx);
            return;
        };
        if matches!(view.read(cx).status(), Status::Exited(_)) {
            self.say("O agente foi encerrado. Reabra para enviar.", false, cx);
            return;
        }
        if self.attention.landing.contains_key(&task) {
            return;
        }
        // Foi a pessoa que mandou, olhando para o terminal.
        self.send_as_person(task, &request, &view, cx);
        match self.attention.queues.get(&task).and_then(|f| f.refusal) {
            Some(Delivery::Asking) => {
                self.say("O agente fez uma pergunta. Responda antes de enviar.", false, cx)
            }
            Some(Delivery::Draft) => {
                self.say("Há texto digitado no terminal. Envie ou apague antes.", false, cx)
            }
            Some(Delivery::Closed) => {
                self.say("O agente foi encerrado. Reabra para enviar.", false, cx)
            }
            _ => {}
        }
    }

    fn set_paused(&mut self, task: i64, paused: bool, cx: &mut Context<Self>) {
        let opened = self
            .agent_view(task)
            .is_some_and(|v| !matches!(v.read(cx).status(), Status::Exited(_)));
        if !paused && !opened {
            self.say("Abra o agente antes de retomar a fila.", false, cx);
            return;
        }
        if let Some(queue) = self.attention.queues.get_mut(&task) {
            queue.paused = paused;
        }
        cx.notify();
    }

    fn remove_queued(&mut self, task: i64, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.store.dequeue(id) {
            self.say(format!("Não apaguei o pedido: {e:#}"), true, cx);
            return;
        }
        if let Some(queue) = self.attention.queues.get_mut(&task) {
            if queue.held == Some(id) {
                if let Some(c) = self.attention.fields.get(&task) {
                    c.input.update(cx, |i, cx| i.set_value("", window, cx));
                }
            }
            queue.remove(id);
        }
        cx.notify();
    }

    fn edit_queued(&mut self, task: i64, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(queue) = self.attention.queues.get_mut(&task) else { return };
        let Some(text) = queue.items.iter().find(|p| p.id == id).map(|p| p.text.clone()) else {
            return;
        };
        queue.held = Some(id);
        if let Some(c) = self.attention.fields.get(&task) {
            c.input.update(cx, |i, cx| {
                let end = text.len();
                i.set_value(text, window, cx);
                i.set_selected_range(end..end, cx);
                i.focus(window, cx);
            });
        }
        cx.notify();
    }

    /// Enter no campo: entra no fim da fila, ou grava o pedido em edição.
    fn submit_queue(&mut self, task: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.attention.fields.get(&task).map(|c| c.input.clone()) else { return };
        let text = input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let queue = self.attention.queues.entry(task).or_default();
        let edited = queue.held.filter(|id| queue.items.iter().any(|p| p.id == *id));
        let saved = match edited {
            Some(id) => self.store.edit_queued(id, &text).map(|_| id),
            None => self.store.enqueue(task, &text),
        };
        match saved {
            Ok(id) => {
                match queue.items.iter_mut().find(|p| p.id == id) {
                    Some(p) => p.text = text,
                    None => queue.items.push(Request { id, text }),
                }
                queue.held = None;
                input.update(cx, |i, cx| i.set_value("", window, cx));
            }
            // O texto fica no campo para tentar de novo.
            Err(e) => self.say(format!("Não gravei o pedido: {e:#}"), true, cx),
        }
        cx.notify();
    }

    fn open_queue(&mut self, task: i64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.attention.fields.contains_key(&task) {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 4)
                    .submit_on_enter(true)
                    .placeholder("Próximo pedido para o agente")
            });
            let sub =
                cx.subscribe_in(&input, window, move |this, _, e: &InputEvent, window, cx| {
                    if matches!(e, InputEvent::PressEnter { shift: false, .. }) {
                        this.submit_queue(task, window, cx);
                    }
                });
            self.attention.fields.insert(task, Field { input, _sub: sub });
        }
        self.attention.expanded.insert(task);
        if let Some(c) = self.attention.fields.get(&task) {
            c.input.update(cx, |i, cx| i.focus(window, cx));
        }
        cx.notify();
    }

    fn close_queue(&mut self, task: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.attention.expanded.remove(&task);
        self.cancel_edit(task, window, cx);
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn cancel_edit(&mut self, task: i64, window: &mut Window, cx: &mut Context<Self>) {
        let was_editing =
            self.attention.queues.get_mut(&task).and_then(|f| f.held.take()).is_some();
        if let Some(c) = self.attention.fields.get(&task).filter(|_| was_editing) {
            c.input.update(cx, |i, cx| i.set_value("", window, cx));
        }
    }

    pub fn toggle_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.active.filter(|id| self.takes_queue(*id)) else {
            self.say("A fila é de terminais com um agente. Escolha um.", false, cx);
            return;
        };
        self.page = Page::Task;
        // A fila fica embaixo do agente: é a aba dele que tem de estar à frente.
        if let Some(set) = self.terminals.get_mut(&task) {
            if let Some(at) = set.tabs.iter().position(|t| t.agent) {
                set.active = at;
            }
        }
        let focused = self.attention.fields.get(&task).is_some_and(|c| {
            gpui::Focusable::focus_handle(c.input.read(cx), cx).is_focused(window)
        });
        if focused && self.attention.expanded.contains(&task) {
            self.close_queue(task, window, cx);
        } else {
            self.open_queue(task, window, cx);
        }
    }

    /// Embaixo do terminal do agente: uma faixa discreta, ou o painel da fila.
    pub fn render_queue(
        &self,
        task: i64,
        tab: Option<&Tab>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.takes_queue(task) {
            return None;
        }
        let queue = self.attention.queues.get(&task);
        let n = queue.map_or(0, |f| f.items.len());
        let open = self.attention.expanded.contains(&task);
        match tab {
            Some(t) if !t.agent => return None,
            None if n == 0 && !open => return None,
            _ => {}
        }
        let paused = queue.is_some_and(|f| f.paused);
        let field = self.attention.fields.get(&task).filter(|_| open);
        let Some(field) = field else {
            let label = match (n, paused) {
                (0, _) => "Escrever o próximo pedido".to_string(),
                (1, false) => "1 pedido na fila".into(),
                (n, false) => format!("{n} pedidos na fila"),
                (n, true) => format!("{n} na fila, pausada"),
            };
            return Some(
                div()
                    .id("faixa-fila")
                    .flex_none()
                    .h(px(28.))
                    .px(px(14.))
                    .border_t_1()
                    .border_color(line())
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(if n > 0 { muted() } else { faint() })
                    .cursor_pointer()
                    .hover(|s| s.bg(hover()).text_color(text()))
                    .tab_index(0)
                    .focus_visible(ring)
                    .child(Icon::new(Lucide::ListOrdered).size(px(12.)))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(div().text_size(px(11.)).text_color(faint()).child("Ctrl Shift L"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_queue(task, window, cx)),
                    )
                    .into_any_element(),
            );
        };

        let state = match queue {
            _ if n == 0 => "",
            Some(f) if f.paused && f.refusal == Some(Delivery::Unseen) => {
                "pausada: o pedido não apareceu no agente; confira antes de retomar"
            }
            Some(f) if f.paused => "pausada: retome para enviar",
            Some(f) if f.refusal == Some(Delivery::Draft) => {
                "esperando: há texto digitado no terminal"
            }
            Some(f) if f.refusal == Some(Delivery::Asking) => "esperando: responda à pergunta",
            _ => "saem quando o agente terminar",
        };
        let editing = queue.and_then(|f| f.held);
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div().flex_none().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child("Fila"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(faint())
                    .child(state),
            )
            .when(n > 0, |d| {
                let label = if paused { "Retomar" } else { "Pausar" };
                d.child(
                    small_button("pausa-fila", label)
                        .when(!paused, |d| d.bg(gpui::transparent_black()).text_color(muted()))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.set_paused(task, !paused, cx)),
                        ),
                )
            })
            .child(
                icon_button(
                    "fechar-fila",
                    IconName::Close,
                    "Esconder a fila (Esc)",
                    cx.listener(move |this, _, window, cx| this.close_queue(task, window, cx)),
                )
                .size(px(22.))
                .tab_index(0)
                .focus_visible(ring),
            );
        let prompts = queue.into_iter().flat_map(|f| f.items.iter()).enumerate().map(|(i, p)| {
            let id = p.id;
            let action = |name: &'static str, icon: Lucide, tip: &'static str| {
                div()
                    .id((name, id as u64))
                    .flex_none()
                    .size(px(24.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(muted())
                    .cursor_pointer()
                    .hover(|s| s.bg(selected()).text_color(text()))
                    .on_mouse_down(MouseButton::Left, keep_focus)
                    .tab_index(0)
                    .focus_visible(ring)
                    .tooltip(super::widgets::tip(tip))
                    .child(Icon::new(icon).size(px(13.)))
            };
            div()
                .flex_none()
                .h(px(28.))
                .pl(px(8.))
                .pr(px(2.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.))
                .hover(|s| s.bg(hover()))
                .when(editing == Some(id), |d| d.bg(selected()))
                .child(div().flex_none().text_color(faint()).child((i + 1).to_string()))
                .child(
                    div()
                        .id(("pedido", id as u64))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .tooltip(plain_tip(p.text.clone()))
                        .child(p.text.split_whitespace().collect::<Vec<_>>().join(" ")),
                )
                .child(action("enviar-ja", Lucide::SendHorizontal, "Enviar agora").on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.focus_queue_field(task, window, cx);
                        this.send_now(task, id, cx)
                    }),
                ))
                .child(action("editar-pedido", Lucide::Pencil, "Editar").on_click(
                    cx.listener(move |this, _, window, cx| this.edit_queued(task, id, window, cx)),
                ))
                .child(action("apagar-pedido", Lucide::Trash, "Apagar").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.focus_queue_field(task, window, cx);
                        this.remove_queued(task, id, window, cx)
                    },
                )))
        });
        let tip = if editing.is_some() {
            "Enter grava · Esc cancela a edição"
        } else {
            "Enter põe na fila · Shift Enter quebra linha · Esc volta ao terminal"
        };
        Some(
            div()
                .flex_none()
                .px(px(12.))
                .py(px(8.))
                .border_t_1()
                .border_color(line())
                .flex()
                .flex_col()
                .gap(px(6.))
                .on_action(cx.listener(move |this, _: &Escape, window, cx| {
                    cx.stop_propagation();
                    if this.attention.queues.get(&task).is_some_and(|f| f.held.is_some()) {
                        this.cancel_edit(task, window, cx);
                        cx.notify();
                    } else {
                        this.close_queue(task, window, cx);
                    }
                }))
                .child(header)
                .child(if n == 0 {
                    div()
                        .px(px(8.))
                        .text_size(px(12.5))
                        .text_color(muted())
                        .child("Nada na fila. O que você escrever sai quando o agente terminar.")
                        .into_any_element()
                } else {
                    div()
                        .id("pedidos")
                        .max_h(px(116.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .children(prompts)
                        .into_any_element()
                })
                .child(Textarea::new(&field.input))
                .child(div().text_size(px(11.)).text_color(faint()).truncate().child(tip))
                .into_any_element(),
        )
    }
}

/// O foco fica onde estava: um botão que some depois do clique levaria os atalhos junto.
fn keep_focus(_: &gpui::MouseDownEvent, window: &mut Window, _: &mut App) {
    window.prevent_default();
}

fn small_button(id: impl Into<gpui::ElementId>, label: &'static str) -> Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex_none()
        .h(px(BUTTON_H))
        .px(px(8.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap(px(6.))
        .bg(hover())
        .text_size(px(12.))
        .text_color(text())
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, keep_focus)
        .hover(|s| s.bg(selected()).text_color(text()))
        .active(|s| s.opacity(0.8))
        .tab_index(0)
        .focus_visible(ring)
        .when(!label.is_empty(), |d| d.child(label))
}

/// “agora”, “3 min”, “1 h 20”.
pub fn elapsed(d: Duration) -> String {
    let min = d.as_secs() / 60;
    match (min / 60, min % 60) {
        (0, 0) => "agora".into(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_says_where_it_came_from() {
        for (task, tab) in [(7, None), (7, Some(4294967301))] {
            assert_eq!(read_tag(&tag(task, tab)), Some((task, tab)));
        }
        for other in ["tarefa-", "tarefa-x", "tarefa-7-aba-", "outra-7"] {
            assert_eq!(read_tag(other), None, "{other}");
        }
    }

    #[test]
    fn readable_durations() {
        let d = |s| elapsed(Duration::from_secs(s));
        assert_eq!(d(59), "agora");
        assert_eq!(d(3 * 60 + 40), "3 min");
        assert_eq!(d(3600), "1 h");
        assert_eq!(d(3600 + 5 * 60), "1 h 05");
    }
}
