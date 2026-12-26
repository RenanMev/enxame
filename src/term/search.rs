//! Busca na tela e no histórico do terminal: a varredura (pura) e a barra.

use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    time::Duration,
};

use alacritty_terminal::{
    grid::{Dimensions as _, Scroll},
    index::{Column, Line},
    term::{cell::Flags, Term},
};
use gpui::{
    actions, div, prelude::*, px, AnyElement, App, Context, Entity, Focusable as _, KeyBinding,
    Subscription, Task, Window,
};
use gpui_component::{
    input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp},
    IconName,
};

use super::view::TerminalView;
use crate::ui::{theme::*, widgets::icon_button};

actions!(terminal, [Search]);

const BAR: &str = "Busca";
/// Mais que isso ninguém percorre, e a contagem passa a ser "9999+".
const MAX_MATCHES: usize = 9_999;
/// Saída contínua não pode fazer a varredura rodar a cada quadro.
const THROTTLE: Duration = Duration::from_millis(150);
/// Linhas do topo e colunas da direita que a barra cobre.
const UNDER_BAR: (i32, usize) = (2, 48);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-k", Search, Some("Terminal")),
        KeyBinding::new("ctrl-shift-k", Search, Some(BAR)),
        KeyBinding::new("ctrl-shift-k", Search, Some("Busca > Input")),
    ]);
}

// ---- varredura ----

/// Um resultado. A linha é contada do começo do histórico.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub start: (i64, usize),
    /// Última célula, incluída.
    pub end: (i64, usize),
    /// Texto da linha lógica e a posição dentro dela: acham o mesmo resultado de
    /// novo depois que a saída nova empurrou tudo.
    line: u64,
    order: usize,
}

fn fold(c: char, exact: bool) -> char {
    if exact {
        c
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

fn wraps<T>(term: &Term<T>, line: i32) -> bool {
    term.grid()[Line(line)][Column(term.columns() - 1)].flags.contains(Flags::WRAPLINE)
}

/// Procura nas linhas de `first` a `last` (numeração do alacritty: zero é o topo da
/// tela), estendidas até fechar as linhas quebradas. Maiúscula na busca liga a diferença.
pub fn scan<T>(term: &Term<T>, needle: &str, first: i32, last: i32) -> Vec<Match> {
    let exact = needle.chars().any(char::is_uppercase);
    let needle: Vec<char> = needle.chars().map(|c| fold(c, exact)).collect();
    let mut out = vec![];
    if needle.is_empty() || term.columns() == 0 {
        return out;
    }
    let top = -(term.grid().history_size() as i32);
    let bottom = term.screen_lines() as i32 - 1;
    let (mut first, last) = (first.clamp(top, bottom), last.clamp(top, bottom));
    while first > top && wraps(term, first - 1) {
        first -= 1;
    }
    let history = term.grid().history_size() as i64;
    // Cada caractere e a célula onde ele está: (letra, linha, coluna, largura).
    let mut text: Vec<(char, i32, usize, usize)> = vec![];
    let mut line = first;
    while line <= bottom {
        for col in 0..term.columns() {
            let cell = &term.grid()[Line(line)][Column(col)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let width = 1 + cell.flags.contains(Flags::WIDE_CHAR) as usize;
            let c = if cell.c == '\t' { ' ' } else { cell.c };
            text.push((fold(c, exact), line, col, width));
            for extra in cell.zerowidth().into_iter().flatten() {
                text.push((fold(*extra, exact), line, col, width));
            }
        }
        let wrapped = line < bottom && wraps(term, line);
        if !wrapped {
            // O preenchimento à direita não é texto.
            while text.last().is_some_and(|t| t.0 == ' ') {
                text.pop();
            }
            find_in(&text, &needle, history, &mut out);
            text.clear();
            if line >= last {
                break;
            }
            // Ficam as mais recentes, que são as que a pessoa vê primeiro.
            if out.len() > 2 * MAX_MATCHES {
                out.drain(..out.len() - MAX_MATCHES - 1);
            }
        }
        line += 1;
    }
    out
}

fn find_in(
    text: &[(char, i32, usize, usize)],
    needle: &[char],
    history: i64,
    out: &mut Vec<Match>,
) {
    let (mut at, mut order, mut mark) = (0, 0, None);
    while at + needle.len() <= text.len() {
        if !needle.iter().zip(&text[at..]).all(|(a, t)| *a == t.0) {
            at += 1;
            continue;
        }
        let line = *mark.get_or_insert_with(|| {
            let mut h = DefaultHasher::new();
            text.iter().for_each(|t| t.0.hash(&mut h));
            h.finish()
        });
        let (first, last) = (text[at], text[at + needle.len() - 1]);
        out.push(Match {
            start: (first.1 as i64 + history, first.2),
            end: (last.1 as i64 + history, last.2 + last.3 - 1),
            line,
            order,
        });
        order += 1;
        at += needle.len();
    }
}

/// Onde foi parar o resultado que estava escolhido. Saída nova só o leva para cima
/// (quando o histórico cheio descarta o começo), então prefere a mesma linha acima.
pub fn relocate(before: &Match, fresh: &[Match]) -> Option<usize> {
    let distance = |a: &Match| {
        let d = before.start.0 - a.start.0;
        (d < 0, d.unsigned_abs())
    };
    let same = fresh
        .iter()
        .enumerate()
        .filter(|(_, a)| a.line == before.line && a.order == before.order)
        .min_by_key(|(_, a)| distance(a));
    same.or_else(|| {
        fresh.iter().enumerate().min_by_key(|(_, a)| {
            (a.start.0.abs_diff(before.start.0), a.start.1.abs_diff(before.start.1))
        })
    })
    .map(|(i, _)| i)
}

// ---- barra ----

pub struct SearchBar {
    field: Entity<InputState>,
    needle: String,
    /// De cima para baixo.
    matches: Vec<Match>,
    current: Option<usize>,
    /// Falso enquanto a primeira varredura deste texto não voltou.
    ready: bool,
    job: Option<Task<()>>,
    dirty: bool,
    /// Colunas e linhas na última conferência: redimensionar muda tudo de lugar.
    size: (usize, usize),
    _sub: Subscription,
}

impl TerminalView {
    pub(super) fn buscar(&mut self, _: &Search, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder("Buscar no terminal"));
            let sub = cx.subscribe_in(&field, window, |this, field, e: &InputEvent, _, cx| {
                match e {
                    InputEvent::Change => {
                        let needle = field.read(cx).value().to_string();
                        this.new_search(needle, cx);
                    }
                    // Enter sobe, para o mais antigo, como a seta para cima.
                    InputEvent::PressEnter { shift, .. } => {
                        this.go(if *shift { 1 } else { -1 }, cx)
                    }
                    _ => {}
                }
            });
            self.search = Some(Box::new(SearchBar {
                field,
                needle: String::new(),
                matches: vec![],
                current: None,
                ready: false,
                job: None,
                dirty: false,
                size: (0, 0),
                _sub: sub,
            }));
        }
        if let Some(b) = &self.search {
            b.field.update(cx, |field, cx| {
                field.focus(window, cx);
                field.select_all(window, cx);
            });
        }
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    fn new_search(&mut self, needle: String, cx: &mut Context<Self>) {
        let Some(b) = &mut self.search else { return };
        if b.needle == needle {
            return;
        }
        b.needle = needle;
        b.ready = false;
        b.matches.clear();
        b.current = None;
        b.job = None;
        b.dirty = false;
        if !b.needle.is_empty() {
            self.scan_in_background(Duration::ZERO, cx);
        }
        cx.notify();
    }

    /// Chegou saída nova ou o tamanho mudou: refaz sem tirar o resultado do lugar.
    pub(super) fn update_search(&mut self, cx: &mut Context<Self>) {
        let Some(b) = &mut self.search else { return };
        if b.needle.is_empty() {
            return;
        }
        if b.job.is_some() {
            b.dirty = true;
            return;
        }
        self.scan_in_background(THROTTLE, cx);
    }

    pub(super) fn check_search(&mut self, size: (usize, usize), cx: &mut Context<Self>) {
        let Some(b) = &mut self.search else { return };
        if b.size != size {
            b.size = size;
            self.update_search(cx);
        }
    }

    fn scan_in_background(&mut self, wait: Duration, cx: &mut Context<Self>) {
        let term = self.term();
        let Some(b) = &mut self.search else { return };
        let needle = b.needle.clone();
        b.job = Some(cx.spawn(async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            this.update(cx, |this, _| {
                if let Some(b) = &mut this.search {
                    b.dirty = false;
                }
            })
            .ok();
            let matches = cx
                .background_spawn(async move {
                    let term = term.lock();
                    let top = -(term.grid().history_size() as i32);
                    scan(&term, &needle, top, term.screen_lines() as i32 - 1)
                })
                .await;
            this.update(cx, |this, cx| this.receive(matches, cx)).ok();
        }));
    }

    fn receive(&mut self, matches: Vec<Match>, cx: &mut Context<Self>) {
        let term = self.term();
        let Some(b) = &mut self.search else { return };
        b.job = None;
        let before = b.current.and_then(|i| b.matches.get(i).cloned());
        let first_time = !b.ready;
        b.current = match before {
            Some(a) => relocate(&a, &matches),
            None => {
                // O mais recente que não está abaixo do que a pessoa está lendo.
                let term = term.lock();
                let grid = term.grid();
                let bottom = grid.history_size() as i64 - grid.display_offset() as i64
                    + grid.screen_lines() as i64;
                matches.iter().rposition(|a| a.start.0 < bottom).or(matches.len().checked_sub(1))
            }
        };
        b.matches = matches;
        b.ready = true;
        let dirty = b.dirty;
        if first_time {
            self.show_current();
        }
        if dirty {
            self.scan_in_background(THROTTLE, cx);
        }
        cx.notify();
    }

    fn go(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(b) = &mut self.search else { return };
        let n = b.matches.len() as isize;
        if n == 0 {
            return;
        }
        let at = b.current.map_or(n - 1, |i| i as isize + step);
        b.current = Some(at.rem_euclid(n) as usize);
        self.show_current();
        cx.notify();
    }

    fn show_current(&mut self) {
        let term = self.term();
        let Some(b) = &self.search else { return };
        let Some(a) = b.current.and_then(|i| b.matches.get(i)) else { return };
        let mut term = term.lock();
        let grid = term.grid();
        let (history, rows) = (grid.history_size() as i32, grid.screen_lines() as i32);
        let offset = grid.display_offset() as i32;
        let line = (a.start.0 - history as i64) as i32;
        let on_screen = line + offset;
        // Visível e fora de baixo da barra: não há por que rolar.
        let covered = on_screen < UNDER_BAR.0 && a.end.1 + UNDER_BAR.1 >= term.columns();
        if (0..rows).contains(&on_screen) && !covered {
            return;
        }
        let new = (rows / 2 - line).clamp(0, history);
        term.scroll_display(Scroll::Delta(new - offset));
    }

    /// Células visíveis a destacar; `true` é o resultado atual.
    pub(super) fn marks<T>(&self, term: &Term<T>) -> HashMap<(usize, usize), bool> {
        let mut out = HashMap::new();
        let Some(b) = self.search.as_ref().filter(|b| !b.needle.is_empty()) else { return out };
        let offset = term.grid().display_offset() as i32;
        let (rows, cols) = (term.screen_lines() as i32, term.columns());
        let history = term.grid().history_size() as i64;
        let current = b.current.and_then(|i| b.matches.get(i)).map(|a| a.start);
        // Só o que está à vista: é barato e acompanha a tela sem atraso.
        for a in scan(term, &b.needle, -offset, rows - 1 - offset) {
            let is_current = Some(a.start) == current;
            let (mut line, mut col) = a.start;
            while (line, col) <= a.end {
                let row = line - history + offset as i64;
                if (0..rows as i64).contains(&row) {
                    out.insert((row as usize, col), is_current);
                }
                col += 1;
                if col >= cols {
                    (line, col) = (line + 1, 0);
                }
            }
        }
        out
    }

    pub(super) fn search_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = self.search.as_ref()?;
        let total = b.matches.len();
        let counted = match (b.needle.is_empty(), b.ready, b.current) {
            (true, ..) => String::new(),
            (_, false, _) => "…".into(),
            (_, _, None) => "nada".into(),
            // O 1 é o mais recente, o de baixo.
            (_, _, Some(i)) if total > MAX_MATCHES => format!("{} de {MAX_MATCHES}+", total - i),
            (_, _, Some(i)) => format!("{} de {total}", total - i),
        };
        let empty = b.ready && total == 0;
        Some(
            div()
                .absolute()
                .top(px(8.))
                .right(px(14.))
                .max_w(px(380.))
                .w_4_5()
                .occlude()
                .key_context(BAR)
                .on_action(cx.listener(Self::buscar))
                .capture_action(cx.listener(|t, _: &Escape, w, cx| {
                    t.close_search(w, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|t, _: &MoveUp, _, cx| {
                    t.go(-1, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|t, _: &MoveDown, _, cx| {
                    t.go(1, cx);
                    cx.stop_propagation();
                }))
                .p(px(4.))
                .flex()
                .items_center()
                .gap(px(2.))
                .rounded(px(8.))
                .border_1()
                .border_color(line_strong())
                .bg(raised())
                .shadow_md()
                .font_family(UI_FONT)
                .text_size(px(13.))
                .text_color(text())
                .child(div().flex_1().min_w_0().child(Input::new(&b.field).appearance(false)))
                .child(
                    div()
                        .flex_none()
                        .px(px(4.))
                        .text_size(px(12.))
                        .text_color(if empty { coral() } else { muted() })
                        .child(counted),
                )
                .child(icon_button(
                    "busca-acima",
                    IconName::ChevronUp,
                    "Resultado acima (Enter)",
                    cx.listener(|t, _, _, cx| t.go(-1, cx)),
                ))
                .child(icon_button(
                    "busca-abaixo",
                    IconName::ChevronDown,
                    "Resultado abaixo (Shift Enter)",
                    cx.listener(|t, _, _, cx| t.go(1, cx)),
                ))
                .child(icon_button(
                    "busca-fechar",
                    IconName::Close,
                    "Fechar (Esc)",
                    cx.listener(|t, _, w, cx| t.close_search(w, cx)),
                ))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::{event::VoidListener, term::Config, vte::ansi::Processor};

    use crate::term::session::Dims;

    fn term(cols: usize, rows: usize, history: usize, bytes: &str) -> Term<VoidListener> {
        let config = Config { scrolling_history: history, ..Config::default() };
        let mut term = Term::new(config, &Dims { cols, rows }, VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, bytes.as_bytes());
        term
    }

    fn all(term: &Term<VoidListener>, needle: &str) -> Vec<((i64, usize), (i64, usize))> {
        let top = -(term.grid().history_size() as i32);
        scan(term, needle, top, term.screen_lines() as i32 - 1)
            .iter()
            .map(|a| (a.start, a.end))
            .collect()
    }

    #[test]
    fn history_and_smart_case() {
        let t = term(20, 3, 100, "Erro um\r\nerro dois\r\nnada\r\n\r\nfim ERRO");
        assert_eq!(all(&t, "erro").len(), 3);
        assert_eq!(all(&t, "Erro"), vec![((0, 0), (0, 3))]);
        assert_eq!(all(&t, ""), vec![]);
        assert_eq!(all(&t, "um   "), vec![], "o preenchimento da linha não conta");
    }

    #[test]
    fn wrapped_lines_and_wide_characters() {
        let t = term(6, 4, 100, "abcdefghij\r\nx日本y");
        assert_eq!(all(&t, "efgh"), vec![((0, 4), (1, 1))]);
        assert_eq!(all(&t, "日本"), vec![((2, 1), (2, 4))]);
        assert_eq!(all(&t, "本y"), vec![((2, 3), (2, 5))]);
        assert_eq!(all(&t, "hijx"), vec![], "quebra de verdade separa");
        // Começando no meio de uma linha quebrada, ela entra inteira.
        assert_eq!(scan(&t, "cdefgh", 1, 1).len(), 1);
    }

    #[test]
    fn the_current_match_stays_put() {
        let a = |t: &Term<VoidListener>| {
            let top = -(t.grid().history_size() as i32);
            scan(t, "alvo", top, t.screen_lines() as i32 - 1)
        };
        let before = a(&term(20, 2, 4, "alvo 1\r\nalvo 2\r\nalvo 3"));
        // Com o histórico cheio, o começo sai e tudo muda de número.
        let after = a(&term(20, 2, 4, "alvo 1\r\nalvo 2\r\nalvo 3\r\na\r\nb\r\nc\r\nd"));
        assert_eq!(before.len(), 3);
        let i = relocate(&before[2], &after).unwrap();
        assert_eq!((after[i].line, after[i].order), (before[2].line, 0));
        assert_eq!(relocate(&before[0], &[]), None);
    }
}
