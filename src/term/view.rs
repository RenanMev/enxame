//! Terminal como componente: teclado, mouse, seleção, colar e estado do agente.

use std::{ops::Range, sync::atomic::Ordering, sync::Arc, time::Instant};

use alacritty_terminal::{
    grid::{Dimensions as _, Scroll},
    index::{Column, Point as GridPoint, Side},
    selection::{Selection, SelectionType},
    term::{viewport_to_point, Term, TermMode},
};
use anyhow::Result;
use gpui::{
    actions, div, point, prelude::*, px, size, App, Bounds, ClipboardItem, Context, Entity,
    EntityInputHandler, EventEmitter, ExternalPaths, FocusHandle, Focusable, Hitbox, KeyBinding,
    KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, NoAction,
    Pixels, Point, ScrollDelta, ScrollEvent, Task, UTF16Selection, Window,
};
use gpui_component::Icon;
use gpui_kit_assets::IconName as Lucide;
use parking_lot::FairMutex;

use super::{
    element::{Metrics, TerminalElement},
    keys, palette,
    session::{Dims, Launch, Proxy, Session, SessionEvent},
    status::{asks_for_reply, Event, Origin, Status, Tracker},
};

use crate::{process::Process, ui::theme};

actions!(terminal, [Copy, Paste, ScrollPageUp, ScrollPageDown, ZoomIn, ZoomOut, ZoomReset]);

const CONTEXT: &str = "Terminal";
const FONT_SIZE: f32 = 13.5;

pub fn bind_keys(cx: &mut App) {
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-c", Copy, ctx),
        KeyBinding::new("ctrl-shift-v", Paste, ctx),
        KeyBinding::new("shift-insert", Paste, ctx),
        KeyBinding::new("shift-pageup", ScrollPageUp, ctx),
        KeyBinding::new("shift-pagedown", ScrollPageDown, ctx),
        KeyBinding::new("ctrl-=", ZoomIn, ctx),
        KeyBinding::new("ctrl-+", ZoomIn, ctx),
        KeyBinding::new("ctrl--", ZoomOut, ctx),
        KeyBinding::new("ctrl-0", ZoomReset, ctx),
        // A biblioteca de componentes usa estas teclas para navegar entre
        // campos; no terminal elas pertencem ao programa.
        KeyBinding::new("tab", NoAction {}, ctx),
        KeyBinding::new("shift-tab", NoAction {}, ctx),
        KeyBinding::new("ctrl-c", NoAction {}, ctx),
    ]);
    super::search::bind_keys(cx);
}

#[derive(Clone, Debug, PartialEq)]
pub enum TerminalEvent {
    /// O estado mudou, ou o mesmo estado agora é de outro pedido.
    StatusChanged(Status),
}

/// O que aconteceu com um texto que o app quis enviar no lugar da pessoa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    /// Há uma pergunta na tela: um Enter poderia aprovar algo por ela.
    Asking,
    /// A pessoa escreveu algo e não enviou; colar juntaria os dois textos.
    Draft,
    /// O programa já saiu.
    Closed,
    /// O texto colado não apareceu na tela: pode não ser o campo de pedidos.
    Unseen,
}

/// Um texto colado e ainda não enviado.
pub struct Pasted {
    text: String,
    before: String,
    touches: u64,
}

type Started = (Session, async_channel::Receiver<SessionEvent>);

pub struct TerminalView {
    pub focus: FocusHandle,
    pub font_size: f32,
    pub marked: Option<String>,
    session: Session,
    metrics: Metrics,
    tracker: Tracker,
    ticker: Option<Task<()>>,
    last_output: Instant,
    /// Caracteres digitados e não enviados; `UNKNOWN` quando não dá para contar.
    draft: usize,
    /// Quantas vezes a pessoa mexeu no terminal.
    touches: u64,
    /// A pessoa mandou parar pelo teclado.
    asked_to_stop: bool,
    selecting: bool,
    /// Botão que o programa do terminal está acompanhando.
    reporting: Option<MouseButton>,
    last_cell: Option<(usize, usize)>,
    scroll_rest: f32,
    _events: Task<()>,
    pub(super) search: Option<Box<super::search::SearchBar>>,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    /// Inicia o processo. Separado de `new` para que a falha chegue a quem pediu.
    pub fn prepare(launch: &Launch) -> Result<Started> {
        Session::spawn(launch, Dims { cols: 100, rows: 30 })
    }

    pub fn new((session, events): Started, cx: &mut Context<Self>) -> Self {
        let task = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this.update(cx, |this, cx| this.on_session(event, cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            focus: cx.focus_handle(),
            font_size: FONT_SIZE,
            marked: None,
            session,
            metrics: Metrics::default(),
            tracker: Tracker::default(),
            ticker: None,
            last_output: Instant::now(),
            draft: 0,
            touches: 0,
            asked_to_stop: false,
            selecting: false,
            reporting: None,
            last_cell: None,
            scroll_rest: 0.,
            _events: task,
            search: None,
        }
    }

    pub fn foreground(&self) -> Option<Vec<String>> {
        self.session.foreground()
    }

    /// O programa desta aba, para reconhecê-lo depois de reabrir o app.
    pub fn process(&self) -> Option<Process> {
        self.session.process()
    }

    pub fn status(&self) -> Status {
        self.tracker.status
    }

    /// O programa saiu com `code` porque alguém o interrompeu. Há os que tratam o Ctrl C e
    /// saem com 0, e o shell soma 128 ao número do sinal que encerrou um filho.
    pub fn cancelled(&self, code: i32) -> bool {
        let signals = [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGKILL, libc::SIGTERM];
        self.asked_to_stop || self.session.stopped() || signals.contains(&(code - 128))
    }

    /// Que sinal levou ao estado atual.
    pub fn origin(&self) -> Option<Origin> {
        self.tracker.origin()
    }

    /// Quantas vezes a pessoa mexeu aqui.
    pub fn touches(&self) -> u64 {
        self.touches
    }

    /// O hook do agente avisou um pedido de permissão. Nada é respondido por isso.
    pub fn agent_asks(&mut self, cx: &mut Context<Self>) {
        self.with_status(cx, |t| t.permission(Instant::now()));
    }

    /// O hook do agente avisou o fim do turno.
    pub fn agent_ended_turn(&mut self, cx: &mut Context<Self>) {
        self.with_status(cx, |t| t.turn_end(Instant::now()));
    }

    /// O que espera a pessoa neste terminal.
    pub fn event(&self) -> Option<Event> {
        self.tracker.event()
    }

    /// A pergunta que ainda pode estar na tela.
    pub fn question(&self) -> Option<Event> {
        self.tracker.question()
    }

    pub fn term(&self) -> Arc<FairMutex<Term<Proxy>>> {
        self.session.term.clone()
    }

    pub fn close(&mut self) {
        self.session.close();
    }

    /// Há uma pergunta aberta. Olha a tela porque abrir a aba ou mexer nas setas já
    /// tira o estado de pergunta, com o menu ainda esperando.
    pub fn asking(&self) -> bool {
        self.tracker.status == Status::NeedsReply || asks_for_reply(&self.session.screen_text())
    }

    /// Há quanto tempo o programa não escreve nada.
    pub fn quiet_for(&self) -> std::time::Duration {
        self.last_output.elapsed()
    }

    pub fn text(&self, above: usize) -> String {
        self.session.text(above)
    }

    /// Cola e envia em nome do app. Nunca por cima de uma pergunta; por cima de um
    /// rascunho, só com `force`.
    pub fn deliver(&mut self, text: &str, force: bool, cx: &mut Context<Self>) -> Delivery {
        match self.paste_for_app(text, force, cx) {
            Ok(_) => self.press_enter(cx),
            Err(refusal) => refusal,
        }
    }

    /// Só cola. O texto de outro agente não ganha um Enter antes de `landed` confirmar
    /// onde ele caiu: num menu que o app não reconhece, o Enter aprovaria algo.
    pub fn paste_for_app(
        &mut self,
        text: &str,
        force: bool,
        cx: &mut Context<Self>,
    ) -> Result<Pasted, Delivery> {
        if self.asking() {
            return Err(Delivery::Asking);
        }
        if self.draft > 0 && !force {
            return Err(Delivery::Draft);
        }
        // Sem colagem marcada, cada quebra de linha enviaria um pedaço do texto.
        let text = if self.session.mode().contains(TermMode::BRACKETED_PASTE) {
            text.to_string()
        } else {
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        self.session.term.lock().scroll_display(Scroll::Bottom);
        let before = self.session.screen_text();
        if !self.session.paste(&text) {
            return Err(Delivery::Closed);
        }
        self.draft = UNKNOWN;
        self.with_status(cx, |t| t.input(Instant::now()));
        cx.notify();
        Ok(Pasted { text, before, touches: self.touches })
    }

    /// O resto de um texto cuja primeira linha já apareceu no campo.
    pub fn paste_rest(&mut self, pasted: &mut Pasted, rest: &str) {
        pasted.text = format!("{}\n{rest}", pasted.text);
        self.session.paste(&format!("\n{rest}"));
    }

    /// Sem colagem marcada o programa lê letra por letra, e uma delas pode ser um atalho.
    pub fn takes_paste(&self) -> bool {
        self.session.mode().contains(TermMode::BRACKETED_PASTE)
    }

    pub fn press_enter(&mut self, cx: &mut Context<Self>) -> Delivery {
        if !self.session.write(vec![b'\r']) {
            return Delivery::Closed;
        }
        self.draft = 0;
        self.with_status(cx, |t| t.input(Instant::now()));
        cx.notify();
        Delivery::Sent
    }

    /// O que impede um Enter depois da colagem.
    pub fn interrupted(&self, pasted: &Pasted) -> Option<Delivery> {
        if matches!(self.tracker.status, Status::Exited(_)) {
            Some(Delivery::Closed)
        } else if self.touches != pasted.touches {
            // A pessoa mexeu no terminal: a decisão é dela.
            Some(Delivery::Draft)
        } else {
            self.asking().then_some(Delivery::Asking)
        }
    }

    /// `None`: ainda não dá para dizer. `Sent`: o fim do texto está no campo, falta o Enter.
    pub fn landed(&self, pasted: &Pasted) -> Option<Delivery> {
        self.interrupted(pasted).or_else(|| {
            shows_paste(&pasted.before, &self.session.screen_text(), &pasted.text)
                .then_some(Delivery::Sent)
        })
    }

    /// A pessoa está olhando para este terminal: "terminou" já foi visto.
    pub fn mark_seen(&mut self, cx: &mut Context<Self>) {
        self.with_status(cx, |t| t.seen());
    }

    fn with_status(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Tracker)) {
        let before = (self.tracker.status, self.tracker.event());
        let origin = self.tracker.origin();
        f(&mut self.tracker);
        self.tell_change(before, cx);
        if self.tracker.origin() != origin {
            cx.notify();
        }
    }

    fn tell_change(&self, (status, event): (Status, Option<Event>), cx: &mut Context<Self>) {
        let now = self.tracker.event();
        // Uma falha vista deixa de esperar, mas o terminal não encerrou de novo.
        if self.tracker.status != status || now.is_some() && now != event {
            cx.emit(TerminalEvent::StatusChanged(self.tracker.status));
        }
        if self.tracker.status != status || now != event {
            cx.notify();
        }
    }

    fn on_session(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        match event {
            SessionEvent::Output => {
                self.session.dirty.store(false, Ordering::Release);
                self.last_output = Instant::now();
                self.with_status(cx, |t| t.output(Instant::now()));
                if self.ticker.is_none() {
                    self.start_ticker(cx);
                }
                self.update_search(cx);
            }
            SessionEvent::Bell => {
                self.session.rang.store(false, Ordering::Release);
                self.with_status(cx, |t| t.bell(Instant::now()));
            }
            SessionEvent::CopyToClipboard(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            SessionEvent::Exited(code) => {
                self.with_status(cx, |t| t.exit(code, Instant::now()));
            }
        }
        cx.notify();
    }

    /// Só roda enquanto houver um silêncio a confirmar; parado, nada acorda.
    fn start_ticker(&mut self, cx: &mut Context<Self>) {
        self.ticker = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            let again = this.update(cx, |this, cx| {
                let before = (this.tracker.status, this.tracker.event());
                let session = &this.session;
                this.tracker.tick(Instant::now(), || session.screen_text());
                this.tell_change(before, cx);
                let again = this.tracker.pending();
                if !again {
                    this.ticker = None;
                }
                again
            });
            if !matches!(again, Ok(true)) {
                break;
            }
        }));
    }

    pub fn layout(&mut self, metrics: Metrics, dims: Dims) {
        self.metrics = metrics;
        if self.session.resize(dims, metrics.cell_width.into(), metrics.line_height.into()) {
            self.tracker.resized(Instant::now());
        }
    }

    /// Resposta a uma pergunta escolhida fora do terminal. Quem chama já releu a tela.
    pub fn answer(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.touches += 1;
        self.session.term.lock().scroll_display(Scroll::Bottom);
        self.session.write(bytes);
        self.with_status(cx, |t| t.answered(Instant::now()));
        if self.ticker.is_none() {
            self.start_ticker(cx);
        }
        cx.notify();
    }

    /// Uma seta, sem mexer no estado, na forma que o modo atual espera.
    pub fn arrow(&mut self, down: bool) {
        let app = self.session.mode().contains(TermMode::APP_CURSOR);
        let key: &[u8] = match (down, app) {
            (true, false) => b"\x1b[B",
            (false, false) => b"\x1b[A",
            (true, true) => b"\x1bOB",
            (false, true) => b"\x1bOA",
        };
        self.touches += 1;
        self.session.write(key.to_vec());
    }

    pub fn has_draft(&self) -> bool {
        self.draft > 0
    }

    fn send(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.draft = leaves_draft(self.draft, &bytes, || self.asking());
        self.asked_to_stop |= stops(&bytes);
        self.touches += 1;
        {
            let mut term = self.session.term.lock();
            term.selection = None;
            term.scroll_display(Scroll::Bottom);
        }
        self.session.write(bytes);
        self.with_status(cx, |t| t.input(Instant::now()));
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_some() {
            return;
        }
        if let Some(bytes) = keys::encode(&event.keystroke, self.session.mode()) {
            self.send(bytes, cx);
            cx.stop_propagation();
        }
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.session.term.lock().scroll_display(Scroll::Bottom);
        self.session.paste(text);
        self.touches += 1;
        self.draft = UNKNOWN;
        self.with_status(cx, |t| t.input(Instant::now()));
        cx.notify();
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.session.term.lock().selection_to_string();
        if let Some(text) = text.filter(|t| !t.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste_action(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.paste_text(&text, cx);
        }
    }

    fn scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        self.session.term.lock().scroll_display(scroll);
        cx.notify();
    }

    fn zoom(&mut self, size: f32, cx: &mut Context<Self>) {
        self.font_size = size.clamp(8., 28.);
        cx.notify();
    }

    // ---- mouse ----

    fn cell_at(&self, position: Point<Pixels>) -> (usize, usize, Side) {
        let m = self.metrics;
        let x = ((position.x - m.origin.x) / m.cell_width).max(0.);
        let y = ((position.y - m.origin.y) / m.line_height).max(0.);
        let col = (x as usize).min(self.session.dims.cols - 1);
        let row = (y as usize).min(self.session.dims.rows - 1);
        let side = if x.fract() < 0.5 && x < self.session.dims.cols as f32 {
            Side::Left
        } else {
            Side::Right
        };
        (row, col, side)
    }

    fn grid_point(&self, row: usize, col: usize) -> GridPoint {
        let offset = self.session.term.lock().grid().display_offset();
        viewport_to_point(offset, GridPoint::new(row, Column(col)))
    }

    /// Avisa o programa sobre o mouse. `button` segue o protocolo do xterm.
    fn report(&mut self, button: u8, pressed: bool, row: usize, col: usize, m: &Modifiers) {
        // Passar o mouse (32) não muda nada; clicar e rolar, sim.
        if button & 32 == 0 {
            self.touches += 1;
            self.tracker.touched();
        }
        let code = button + 4 * m.shift as u8 + 8 * m.alt as u8 + 16 * m.control as u8;
        if self.session.mode().contains(TermMode::SGR_MOUSE) {
            let end = if pressed { 'M' } else { 'm' };
            self.session.write(format!("\x1b[<{code};{};{}{end}", col + 1, row + 1));
        } else if col < 223 && row < 223 {
            let code = if pressed { code } else { 3 + (code & !3) };
            self.session.write(vec![0x1b, b'[', b'M', 32 + code, 33 + col as u8, 33 + row as u8]);
        }
    }

    fn button_code(button: MouseButton) -> Option<u8> {
        match button {
            MouseButton::Left => Some(0),
            MouseButton::Middle => Some(1),
            MouseButton::Right => Some(2),
            _ => None,
        }
    }

    fn on_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let (row, col, side) = self.cell_at(e.position);
        if e.modifiers.control && e.button == MouseButton::Left {
            if let Some(url) = self.url_at(row, col) {
                cx.open_url(&url);
                return;
            }
        }
        // Shift devolve o mouse para a seleção, como em outros terminais.
        if self.session.mode().intersects(TermMode::MOUSE_MODE) && !e.modifiers.shift {
            if let Some(code) = Self::button_code(e.button) {
                self.report(code, true, row, col, &e.modifiers);
                self.reporting = Some(e.button);
                self.last_cell = Some((row, col));
            }
            return;
        }
        match e.button {
            MouseButton::Left => {
                let kind = match e.click_count {
                    2 => SelectionType::Semantic,
                    3 => SelectionType::Lines,
                    _ if e.modifiers.alt => SelectionType::Block,
                    _ => SelectionType::Simple,
                };
                let at = self.grid_point(row, col);
                self.session.term.lock().selection = Some(Selection::new(kind, at, side));
                self.selecting = true;
                cx.notify();
            }
            MouseButton::Middle => {
                if let Some(text) = cx.read_from_primary().and_then(|i| i.text()) {
                    self.paste_text(&text, cx);
                }
            }
            _ => {}
        }
    }

    fn on_move(&mut self, e: &MouseMoveEvent, inside: bool, cx: &mut Context<Self>) {
        let (row, col, side) = self.cell_at(e.position);
        if self.selecting {
            if e.pressed_button != Some(MouseButton::Left) {
                self.selecting = false;
                return;
            }
            // Arrastar para além da borda rola o histórico.
            let bottom =
                self.metrics.origin.y + self.metrics.line_height * self.session.dims.rows as f32;
            if e.position.y < self.metrics.origin.y {
                self.session.term.lock().scroll_display(Scroll::Delta(1));
            } else if e.position.y > bottom {
                self.session.term.lock().scroll_display(Scroll::Delta(-1));
            }
            let at = self.grid_point(row, col);
            if let Some(selection) = self.session.term.lock().selection.as_mut() {
                selection.update(at, side);
            }
            cx.notify();
            return;
        }
        if self.last_cell == Some((row, col)) {
            return;
        }
        let mode = self.session.mode();
        if let Some(code) = self.reporting.and_then(Self::button_code) {
            if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
                self.report(32 + code, true, row, col, &e.modifiers);
            }
            self.last_cell = Some((row, col));
        } else if inside && mode.contains(TermMode::MOUSE_MOTION) && !e.modifiers.shift {
            self.report(35, true, row, col, &e.modifiers);
            self.last_cell = Some((row, col));
        }
    }

    fn on_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        if let Some(code) = self.reporting.take().and_then(Self::button_code) {
            let (row, col, _) = self.cell_at(e.position);
            self.report(code, false, row, col, &e.modifiers);
        }
        if std::mem::take(&mut self.selecting) {
            let mut term = self.session.term.lock();
            match term.selection_to_string().filter(|t| !t.is_empty()) {
                Some(_text) => {
                    cx.write_to_primary(ClipboardItem::new_string(_text));
                }
                None => term.selection = None,
            }
            drop(term);
            cx.notify();
        }
    }

    fn on_wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let lines = match e.delta {
            ScrollDelta::Lines(d) => d.y * 3.,
            ScrollDelta::Pixels(d) => d.y / self.metrics.line_height,
        };
        self.scroll_rest += lines;
        let whole = self.scroll_rest.trunc() as i32;
        if whole == 0 {
            return;
        }
        self.scroll_rest -= whole as f32;
        let mode = self.session.mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !e.modifiers.shift {
            let (row, col, _) = self.cell_at(e.position);
            // Uma volta da roda são três linhas, mas um evento para o programa.
            for _ in 0..(whole.unsigned_abs().div_ceil(3)) {
                self.report(if whole > 0 { 64 } else { 65 }, true, row, col, &e.modifiers);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key = match (whole > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => "\x1bOA",
                (true, false) => "\x1b[A",
                (false, true) => "\x1bOB",
                (false, false) => "\x1b[B",
            };
            self.touches += 1;
            self.session.write(key.repeat(whole.unsigned_abs() as usize));
        } else {
            self.scroll(Scroll::Delta(whole), cx);
        }
    }

    fn url_at(&self, row: usize, col: usize) -> Option<String> {
        let at = self.grid_point(row, col);
        let term = self.session.term.lock();
        let url = match term.grid()[at].hyperlink() {
            Some(link) => link.uri().to_string(),
            None => {
                let line: String =
                    (0..term.columns()).map(|c| term.grid()[at.line][Column(c)].c).collect();
                find_url(&line, col)?
            }
        };
        // Um agente pode imprimir qualquer endereço; só páginas web abrem.
        (url.starts_with("https://") || url.starts_with("http://")).then_some(url)
    }

    pub fn listen_mouse(view: &Entity<Self>, hitbox: &Hitbox, window: &mut Window) {
        let (v, h) = (view.clone(), hitbox.clone());
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase.bubble() && h.is_hovered(window) {
                v.update(cx, |v, cx| v.on_down(e, window, cx));
            }
        });
        let (v, h) = (view.clone(), hitbox.clone());
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase.bubble() {
                let inside = h.is_hovered(window);
                v.update(cx, |v, cx| v.on_move(e, inside, cx));
            }
        });
        let v = view.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase.bubble() {
                v.update(cx, |v, cx| v.on_up(e, cx));
            }
        });
        let (v, h) = (view.clone(), hitbox.clone());
        window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
            if phase.bubble() && h.should_handle_scroll(window) {
                v.update(cx, |v, cx| v.on_wheel(e, cx));
            }
        });
    }
}

/// Caminho pronto para colar num shell, com um espaço no fim para separar o próximo.
fn quoted(path: &str) -> String {
    crate::text::shell_quote(path) + " "
}

fn find_url(line: &str, col: usize) -> Option<String> {
    let chars: Vec<char> = line.chars().collect();
    let stop = |c: char| c.is_whitespace() || c == '\0' || "\"'<>`│".contains(c);
    if stop(*chars.get(col)?) {
        return None;
    }
    let start = chars[..col].iter().rposition(|c| stop(*c)).map_or(0, |i| i + 1);
    let end = chars[col..].iter().position(|c| stop(*c)).map_or(chars.len(), |i| col + i);
    let word: String = chars[start..end].iter().collect();
    let url = &word[word.find("http")?..];
    Some(url.trim_end_matches(['.', ',', ';', ':', ')', ']', '!', '?']).to_string())
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A barra de busca é irmã do terminal, não filha: as teclas dela não chegam ao programa.
        let search = self.search_bar(cx);
        // Lendo o histórico: a saída nova está abaixo da tela.
        let above = self.session.term.lock().grid().display_offset() > 0;
        let terminal = div()
            .id("terminal")
            .relative()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .bg(gpui::rgb(palette::BACKGROUND))
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::buscar))
            .on_action(cx.listener(Self::paste_action))
            .on_action(cx.listener(|t, _: &ScrollPageUp, _, cx| t.scroll(Scroll::PageUp, cx)))
            .on_action(cx.listener(|t, _: &ScrollPageDown, _, cx| t.scroll(Scroll::PageDown, cx)))
            .on_action(cx.listener(|t, _: &ZoomIn, _, cx| t.zoom(t.font_size + 1., cx)))
            .on_action(cx.listener(|t, _: &ZoomOut, _, cx| t.zoom(t.font_size - 1., cx)))
            .on_action(cx.listener(|t, _: &ZoomReset, _, cx| t.zoom(FONT_SIZE, cx)))
            // Um arquivo solto aqui entra como caminho, pronto para o agente ler.
            .on_drop(cx.listener(|t, files: &ExternalPaths, window, cx| {
                let text: String =
                    files.paths().iter().map(|p| quoted(&p.to_string_lossy())).collect();
                window.focus(&t.focus, cx);
                t.paste_text(&text, cx);
            }))
            .child(TerminalElement { view: cx.entity() })
            .when(above, |d| {
                d.child(
                    div()
                        .id("voltar-ao-fim")
                        .absolute()
                        .bottom(px(14.))
                        .right(px(18.))
                        .h(px(30.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(theme::line_strong())
                        .bg(theme::raised())
                        .shadow_md()
                        .occlude()
                        .cursor_pointer()
                        .font_family(theme::UI_FONT)
                        .text_size(px(12.5))
                        .text_color(theme::muted())
                        .hover(|s| s.bg(theme::selected()).text_color(theme::text()))
                        .child(Icon::new(Lucide::ArrowDown).size(px(13.)))
                        .child("Voltar ao fim")
                        .on_click(cx.listener(|t, _, _, cx| t.scroll(Scroll::Bottom, cx))),
                )
            });
        div().relative().size_full().child(terminal).children(search)
    }
}

/// Texto digitado e composição de acentos (´ + a = á).
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|t| 0..t.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if text.is_empty() {
            cx.notify();
        } else {
            self.send(text.as_bytes().to_vec(), cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!text.is_empty()).then(|| text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let cursor = self.session.term.lock().grid().cursor.point;
        let m = self.metrics;
        Some(Bounds::new(
            m.origin
                + point(
                    m.cell_width * cursor.column.0 as f32,
                    m.line_height * cursor.line.0.max(0) as f32,
                ),
            size(px(2.), m.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

const UNKNOWN: usize = usize::MAX;

/// Ctrl C ou Ctrl \, também na forma do protocolo do kitty.
fn stops(bytes: &[u8]) -> bool {
    matches!(bytes, [3] | [0x1c])
        || bytes.starts_with(b"\x1b[99;5")
        || bytes.starts_with(b"\x1b[92;5")
}

/// Quanto texto sobra por enviar depois destas teclas. A resposta a um menu não conta.
fn leaves_draft(before: usize, bytes: &[u8], asking: impl Fn() -> bool) -> usize {
    match bytes {
        // Enter, Ctrl C e Ctrl U esvaziam a linha.
        b"\r" | [0x03] | [0x15] => 0,
        [0x7f] if before != UNKNOWN => before.saturating_sub(1),
        // A seta para cima traz um pedido do histórico.
        b"\x1b[A" | b"\x1bOA" if !asking() => UNKNOWN,
        [first, ..] if *first >= 0x20 && *first != 0x7f && (before > 0 || !asking()) => {
            before.saturating_add(String::from_utf8_lossy(bytes).chars().count())
        }
        _ => before,
    }
}

/// Se a colagem apareceu inteira na tela: o fim dela, ou o resumo que os agentes mostram
/// no lugar de um texto longo. O campo quebra linhas e desenha bordas no meio.
fn shows_paste(before: &str, after: &str, pasted: &str) -> bool {
    const PIECE: usize = 24;
    let squash = |t: &str| -> String {
        t.chars().filter(|c| !c.is_whitespace() && !('\u{2500}'..='\u{259f}').contains(c)).collect()
    };
    let (before, after, pasted) = (squash(before), squash(after), squash(pasted));
    let size = pasted.chars().count();
    let tail: String = pasted.chars().skip(size.saturating_sub(PIECE)).collect();
    let grew = |piece: &str| {
        !piece.is_empty() && after.matches(piece).count() > before.matches(piece).count()
    };
    grew(&tail) || grew("[Pasted")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paste_only_counts_when_it_shows_up() {
        let text =
            "[Pedido do terminal 3, “Login”, pelo Enxame. Não foi a pessoa.]\nRode os testes";
        let menu = "Apply this change?\n  * Keep\n    Discard";
        assert!(!shows_paste(menu, menu, text), "um menu desconhecido engole a colagem");
        assert!(!shows_paste(menu, "Applied!", text));
        let field = "│ > soa.]            │\n│   Rode os te      │\n│   stes            │";
        let text_end = "Não foi a pessoa.]\nRode os testes";
        assert!(
            shows_paste("│ >  │", field, &text_end[text_end.len() - 20..]),
            "quebrado entre as bordas do campo"
        );
        assert!(shows_paste(">", "> [Pasted text #1 +2 lines]", text));
        assert!(shows_paste(">", "o Enxame. Não foi a pessoa.]\n  Rode os testes", text));
        // Só o começo chegou, ou é o mesmo pedido de antes ainda na tela.
        assert!(!shows_paste(">", "> [Pedido do terminal 3, “Login”, pelo Enxame.", text));
        assert!(!shows_paste(field, field, &text_end[text_end.len() - 20..]));
    }

    #[test]
    fn dropped_paths() {
        assert_eq!(quoted("/tmp/ação.rs"), "/tmp/ação.rs ");
        assert_eq!(quoted("/tmp/a b"), "'/tmp/a b' ");
        assert_eq!(quoted("/tmp/$(x)'s"), r"'/tmp/$(x)'\''s' ");
    }

    #[test]
    fn urls() {
        let line = "veja (https://a.dev/x?y=1). fim";
        assert_eq!(find_url(line, 10).as_deref(), Some("https://a.dev/x?y=1"));
        assert_eq!(find_url(line, 1), None);
        assert_eq!(find_url(line, 4), None);
    }

    #[test]
    fn drafts() {
        let idle = || false;
        assert_eq!(leaves_draft(0, "ã".as_bytes(), idle), 1);
        assert_eq!(leaves_draft(1, b"\x7f", idle), 0, "apagou tudo");
        assert_eq!(leaves_draft(2, b"\x1b[D", idle), 2, "mover o cursor não envia");
        assert_eq!(leaves_draft(0, b"\x1b[D", idle), 0);
        assert_eq!(leaves_draft(2, b"\r", idle), 0);
        assert_eq!(leaves_draft(0, b"1", || true), 0, "resposta a um menu");
        assert_eq!(leaves_draft(0, b"\x1b[A", idle), UNKNOWN, "pedido do histórico");
        assert_eq!(leaves_draft(0, b"\x1b[A", || true), 0);
        assert_eq!(leaves_draft(UNKNOWN, b"\x7f", idle), UNKNOWN);
    }
}
