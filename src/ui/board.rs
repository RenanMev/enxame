//! O quadro onde um fluxo é desenhado: posição de tudo, acertos do mouse e a pintura.
//! Serve ao editor e ao acompanhamento de um fluxo rodando.

use std::{cell::Cell, rc::Rc};

use gpui::{
    canvas, div, fill, point, prelude::*, px, size, Bounds, Div, FontWeight, Hsla, PathBuilder,
    Pixels, Point, SharedString, Window,
};
use gpui_component::Icon;
use gpui_kit_assets::IconName as Lucide;

use super::{theme::*, widgets::*};
use crate::{
    flow::model::{
        exit_y, height, lane_label, shows_text, Exit, Flow, Kind, Step, StepId, CONVERSATION, EXIT,
        HEAD, SKILLS, TEXT, WIDTH,
    },
    harness::Harness,
};

type P = (f32, f32);

pub struct Board {
    x: f32,
    y: f32,
    pub zoom: f32,
    /// Onde o quadro está na janela; quem desenha é que sabe.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    fit: bool,
}

impl Default for Board {
    fn default() -> Self {
        Self { x: 0., y: 0., zoom: 1., bounds: Rc::default(), fit: true }
    }
}

impl Board {
    pub fn request_fit(&mut self) {
        self.fit = true;
    }

    /// Enquadra o fluxo, se pedido e se o tamanho do quadro já for conhecido.
    pub fn settle(&mut self, flow: &Flow) {
        let b = self.bounds.get().size;
        let (w, h) = (f32::from(b.width), f32::from(b.height));
        if !self.fit || w < 1. || h < 1. || flow.steps.is_empty() {
            return;
        }
        self.fit = false;
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for s in &flow.steps {
            x0 = x0.min(s.x);
            y0 = y0.min(s.y);
            x1 = x1.max(s.x + WIDTH);
            y1 = y1.max(s.y + height(s));
        }
        // Espaço embaixo para as linhas de devolução.
        y1 += 50.;
        let full = ((w - 64.) / (x1 - x0)).min((h - 64.) / (y1 - y0)).min(1.05);
        self.zoom = full.max(0.45);
        self.x = if full < 0.45 {
            32. - x0 * self.zoom
        } else {
            (w - (x1 - x0) * self.zoom) / 2. - x0 * self.zoom
        };
        self.y = ((h - (y1 - y0) * self.zoom) / 2.).max(32.) - y0 * self.zoom;
    }

    pub fn locate(&self, p: Point<Pixels>) -> P {
        let o = self.bounds.get().origin;
        ((f32::from(p.x - o.x) - self.x) / self.zoom, (f32::from(p.y - o.y) - self.y) / self.zoom)
    }

    /// O mesmo ponto, medido do canto do quadro.
    pub fn local(&self, p: P) -> P {
        (p.0 * self.zoom + self.x, p.1 * self.zoom + self.y)
    }

    pub fn size(&self) -> P {
        let s = self.bounds.get().size;
        (s.width.into(), s.height.into())
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.x += dx;
        self.y += dy;
    }

    /// Aproxima mantendo parado o ponto sob o mouse, ou o centro.
    pub fn zoom_by(&mut self, factor: f32, at: Option<Point<Pixels>>) {
        let b = self.bounds.get();
        let at = at.unwrap_or_else(|| b.center());
        let (cx, cy) = (f32::from(at.x - b.origin.x), f32::from(at.y - b.origin.y));
        let zoom = (self.zoom * factor).clamp(0.35, 1.75);
        self.x = cx - (cx - self.x) * zoom / self.zoom;
        self.y = cy - (cy - self.y) * zoom / self.zoom;
        self.zoom = zoom;
    }

    /// Traz a etapa para dentro do que aparece.
    pub fn reveal(&mut self, step: &Step, covered: f32) {
        let (w, h) = self.size();
        let w = w - covered;
        if w < 1. {
            return;
        }
        let (x, y) = self.local((step.x, step.y));
        let (r, b) = self.local((step.x + WIDTH, step.y + height(step)));
        self.x -= (r - w + 24.).max(0.);
        self.y -= (b - h + 24.).max(0.);
        let (x, y) = (x - (r - w + 24.).max(0.), y - (b - h + 24.).max(0.));
        self.x += (24. - x).max(0.);
        self.y += (24. - y).max(0.);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Port(StepId, Exit),
    Step(StepId),
    Link(StepId, Exit, StepId),
    Empty,
}

fn port(step: &Step, exit: Exit) -> P {
    let index = step.exits().iter().position(|e| *e == exit).unwrap_or(0);
    (step.x + WIDTH, step.y + exit_y(step, index))
}

fn entry(step: &Step) -> P {
    (step.x, step.y + HEAD / 2.)
}

pub fn hit(flow: &Flow, (x, y): P) -> Hit {
    // As de cima foram desenhadas por último.
    for s in flow.steps.iter().rev() {
        for exit in s.exits() {
            let (px, py) = port(s, *exit);
            if (px - x).hypot(py - y) < 15. {
                return Hit::Port(s.id, *exit);
            }
        }
    }
    if let Some(s) = step_at(flow, (x, y)) {
        return Hit::Step(s);
    }
    links(flow)
        .into_iter()
        .find(|l| {
            let half = if l.back { 50. } else { 13. };
            (l.mid.0 - x).abs() < half && (l.mid.1 - y).abs() < 13.
        })
        .map_or(Hit::Empty, |l| Hit::Link(l.from, l.exit, l.to))
}

pub fn step_at(flow: &Flow, (x, y): P) -> Option<StepId> {
    let inside = |s: &&Step| x >= s.x && x <= s.x + WIDTH && y >= s.y && y <= s.y + height(s);
    flow.steps.iter().rev().find(inside).map(|s| s.id)
}

enum Seg {
    Line(P),
    Curve(P, P, P),
}

struct Link {
    from: StepId,
    exit: Exit,
    to: StepId,
    start: P,
    segs: Vec<Seg>,
    mid: P,
    back: bool,
}

fn forward(a: P, b: P) -> Vec<Seg> {
    let d = ((b.0 - a.0).abs() / 2.).max(30.);
    vec![Seg::Curve((a.0 + d, a.1), (b.0 - d, b.1), b)]
}

/// Para trás, a linha desce, passa por baixo de tudo e sobe na etapa de destino.
fn backward(a: P, b: P, bottom: f32) -> Vec<Seg> {
    let r = 11.;
    let (x1, x2) = (a.0 + 24., b.0 - 22.);
    let corner = |from: P, at: P, to: P| {
        let k = 0.45;
        let mix = |p: P| (p.0 + (at.0 - p.0) * (1. - k), p.1 + (at.1 - p.1) * (1. - k));
        Seg::Curve(mix(from), mix(to), to)
    };
    vec![
        Seg::Line((x1 - r, a.1)),
        corner((x1 - r, a.1), (x1, a.1), (x1, a.1 + r)),
        Seg::Line((x1, bottom - r)),
        corner((x1, bottom - r), (x1, bottom), (x1 - r, bottom)),
        Seg::Line((x2 + r, bottom)),
        corner((x2 + r, bottom), (x2, bottom), (x2, bottom - r)),
        Seg::Line((x2, b.1 + r)),
        corner((x2, b.1 + r), (x2, b.1), (x2 + r, b.1)),
        Seg::Line(b),
    ]
}

fn links(flow: &Flow) -> Vec<Link> {
    let mut out = vec![];
    let mut backs = 0.;
    for s in &flow.steps {
        for exit in s.exits() {
            for to in s.targets(*exit) {
                let Some(t) = flow.step(*to) else { continue };
                let (a, b) = (port(s, *exit), entry(t));
                let back = b.0 <= a.0 + 10.;
                let (segs, mid) = if back {
                    let (lo, hi) = (t.x.min(s.x) - 30., t.x.max(s.x) + WIDTH + 30.);
                    let mut between: Vec<&Step> =
                        flow.steps.iter().filter(|q| q.x < hi && q.x + WIDTH > lo).collect();
                    between.sort_by(|a, b| a.y.total_cmp(&b.y));
                    let mut bottom = (s.y + height(s)).max(t.y + height(t)) + 34.;
                    for q in between {
                        if q.y - 18. < bottom && q.y + height(q) + 18. > bottom {
                            bottom = q.y + height(q) + 34.;
                        }
                    }
                    bottom += backs * 30.;
                    backs += 1.;
                    (backward(a, b, bottom), ((a.0 + 24. + b.0 - 22.) / 2., bottom))
                } else {
                    (forward(a, b), ((a.0 + b.0) / 2., (a.1 + b.1) / 2.))
                };
                out.push(Link { from: s.id, exit: *exit, to: *to, start: a, segs, mid, back });
            }
        }
    }
    out
}

/// Como uma etapa aparece agora.
pub struct Look {
    pub harness: Option<Harness>,
    pub selected: bool,
    /// Estado durante a execução: cor, ponto cheio e o texto.
    pub state: Option<(Hsla, bool, SharedString)>,
    pub lane: String,
}

/// O que o quadro mostra além do fluxo.
#[derive(Clone, Default)]
pub struct Extra {
    /// Linha sendo puxada de uma saída até o mouse.
    pub pulling: Option<(StepId, Exit, P)>,
    /// Etapa que receberia a ligação.
    pub target: Option<StepId>,
    pub editable: bool,
}

pub fn draw(board: &Board, flow: &Flow, extra: Extra, look: impl Fn(&Step) -> Look) -> Div {
    let z = board.zoom;
    let origin = (board.x, board.y);
    let at = move |p: P| (p.0 * z + origin.0, p.1 * z + origin.1);
    let all = links(flow);
    let badges: Vec<_> = all
        .iter()
        .filter(|l| l.back || extra.editable)
        .map(|l| {
            let (x, y) = at(l.mid);
            let max = || match (flow.attempts, flow.step(l.from).map_or(0, |s| s.max_returns)) {
                (Some(1), _) => "1 tentativa".to_string(),
                (Some(n), _) => format!("até {n} tentativas"),
                (None, 1) => "volta até 1 vez".into(),
                (None, n) => format!("volta até {n} vezes"),
            };
            badge(x, y, z, (l.back && l.exit == Exit::No).then(max))
        })
        .collect();
    let pulled = extra.pulling.and_then(|(id, exit, to)| {
        let a = port(flow.step(id)?, exit);
        Some((a, forward(a, to)))
    });
    let bounds = board.bounds.clone();
    let lines = canvas(
        move |b, window: &mut Window, _| {
            if bounds.replace(b).size != b.size {
                // Só agora se sabe o tamanho: o próximo quadro enquadra.
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        move |b, _, window, _| {
            paint_dots(b, origin, z, window);
            let abs = |p: P| {
                let (x, y) = at(p);
                point(b.origin.x + px(x), b.origin.y + px(y))
            };
            for l in &all {
                let color = if l.exit == Exit::No { coral().opacity(0.75) } else { faint() };
                paint(l.start, &l.segs, color, z, &abs, window);
            }
            if let Some((start, segs)) = &pulled {
                paint(*start, segs, accent(), z, &abs, window);
            }
        },
    )
    .absolute()
    .size_full();
    let cards = flow.steps.iter().map(|s| {
        let (x, y) = at((s.x, s.y));
        card(s, look(s), z, extra.target == Some(s.id), flow.conversation_label(s))
            .left(px(x))
            .top(px(y))
    });
    // Por cima dos cartões: a borda deles cortaria os pontos ao meio.
    let ports = flow.steps.iter().flat_map(|s| {
        s.exits().iter().map(move |exit| {
            let (x, y) = at(port(s, *exit));
            let size = 11. * z;
            let color = if *exit == Exit::No { coral() } else { muted() };
            div()
                .absolute()
                .left(px(x - size / 2.))
                .top(px(y - size / 2.))
                .size(px(size))
                .rounded_full()
                .bg(raised())
                .child(dot(size, color, !s.targets(*exit).is_empty()))
        })
    });
    div().relative().size_full().overflow_hidden().bg(base()).child(lines).when(!board.fit, |d| {
        d.children(cards.collect::<Vec<_>>()).children(ports.collect::<Vec<_>>()).children(badges)
    })
}

fn paint_dots(b: Bounds<Pixels>, origin: P, z: f32, window: &mut Window) {
    let gap = 28. * z.max(0.6);
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let mut y = origin.1.rem_euclid(gap);
    while y < h {
        let mut x = origin.0.rem_euclid(gap);
        while x < w {
            let at = point(b.origin.x + px(x), b.origin.y + px(y));
            window.paint_quad(fill(Bounds::new(at, size(px(1.5), px(1.5))), line_strong()));
            x += gap;
        }
        y += gap;
    }
}

fn paint(
    start: P,
    segs: &[Seg],
    color: Hsla,
    z: f32,
    abs: &impl Fn(P) -> Point<Pixels>,
    window: &mut Window,
) {
    let mut path = PathBuilder::stroke(px((1.7 * z).max(1.)));
    path.move_to(abs(start));
    let mut end = start;
    for seg in segs {
        match seg {
            Seg::Line(p) => {
                path.line_to(abs(*p));
                end = *p;
            }
            Seg::Curve(a, b, p) => {
                path.cubic_bezier_to(abs(*p), abs(*a), abs(*b));
                end = *p;
            }
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
    // Toda ligação chega pela esquerda, então a ponta aponta sempre para a direita.
    let mut tip = PathBuilder::fill();
    tip.move_to(abs((end.0, end.1)));
    tip.line_to(abs((end.0 - 9., end.1 - 5.)));
    tip.line_to(abs((end.0 - 9., end.1 + 5.)));
    tip.close();
    if let Ok(path) = tip.build() {
        window.paint_path(path, color);
    }
}

/// No meio da ligação: o limite de voltas, ou o ponto onde se insere uma etapa.
fn badge(x: f32, y: f32, z: f32, max: Option<String>) -> Div {
    let (w, h) = if max.is_some() { (100. * z, 22. * z) } else { (20. * z, 20. * z) };
    div()
        .absolute()
        .left(px(x - w / 2.))
        .top(px(y - h / 2.))
        .w(px(w))
        .h(px(h))
        .rounded(px(h / 2.))
        .border_1()
        .border_color(line_strong())
        .bg(base())
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11. * z))
        .text_color(muted())
        .map(|d| match max {
            Some(text) => d.child(text),
            None => d.child(Icon::new(Lucide::Plus).size(px(11. * z))),
        })
}

pub fn kind_icon(kind: Kind) -> Lucide {
    match kind {
        Kind::Start => Lucide::Flag,
        Kind::Agent => Lucide::Bot,
        Kind::Command => Lucide::SquareTerminal,
        Kind::Human => Lucide::UserCheck,
        Kind::Join => Lucide::GitMerge,
    }
}

pub fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Start => "Início do fluxo",
        Kind::Agent => "Agente",
        Kind::Command => "Comando",
        Kind::Human => "Você confere",
        Kind::Join => "Espera os caminhos",
    }
}

pub fn step_tile(kind: Kind, harness: Option<&Harness>, size: f32) -> Div {
    if let Some(h) = harness.filter(|_| kind == Kind::Agent) {
        return harness_tile(h, size);
    }
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.24))
        .bg(selected())
        .text_color(text())
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(kind_icon(kind)).size(px(size * 0.6)))
}

fn card(s: &Step, look: Look, z: f32, target: bool, conversation: String) -> Div {
    let p = |v: f32| px(v * z);
    let agent = look.harness.as_ref().map(|h| h.name.clone());
    let mut detail: String = match (&look.state, s.kind) {
        (Some((_, _, text)), _) => text.to_string(),
        (None, Kind::Agent) => match (agent.clone(), s.model.trim()) {
            (Some(name), "") => name,
            (Some(name), model) => format!("{name} · {model}"),
            (None, _) => "Agente".into(),
        },
        (None, kind) => kind_label(kind).into(),
    };
    if !look.lane.is_empty() {
        detail = format!("{detail} · {}", lane_label(&look.lane));
    }
    let tone = look.state.as_ref().filter(|(_, on, _)| *on).map(|(c, _, _)| *c);
    let text: SharedString = if s.kind == Kind::Join {
        let who = agent.unwrap_or_else(|| s.harness.clone());
        format!("Se houver conflito, {who} resolve.").into()
    } else {
        s.text.trim().to_string().into()
    };
    let command = s.kind == Kind::Command;
    div()
        .absolute()
        .w(p(WIDTH))
        .h(p(height(s)))
        .rounded(p(10.))
        .border_1()
        // O estado pinta a borda mais fraco, para não parecer a etapa escolhida.
        .border_color(if target || look.selected {
            accent()
        } else {
            tone.map_or(line_strong(), |c| c.opacity(0.5))
        })
        .bg(raised())
        .child(
            div()
                .h(p(HEAD))
                .px(p(12.))
                .flex()
                .items_center()
                .gap(p(10.))
                .child(step_tile(s.kind, look.harness.as_ref(), 26. * z))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(p(13.5))
                                .line_height(p(19.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(if s.name.trim().is_empty() {
                                    "Sem nome".to_string()
                                } else {
                                    s.name.clone()
                                }),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(p(11.5))
                                .line_height(p(16.))
                                .text_color(tone.unwrap_or(muted()))
                                .child(detail),
                        ),
                )
                .children(look.state.map(|(color, on, _)| dot(DOT * z, color, on))),
        )
        .when(s.kind == Kind::Agent, |d| {
            d.child(
                div()
                    .h(p(CONVERSATION))
                    .px(p(12.))
                    .truncate()
                    .text_size(p(11.5))
                    .line_height(p(20.))
                    .text_color(muted())
                    .child(conversation),
            )
        })
        .when(shows_text(s), |d| {
            d.child(
                div()
                    .h(p(TEXT))
                    .px(p(12.))
                    .overflow_hidden()
                    .text_size(p(12.))
                    .line_height(p(18.))
                    .text_color(muted())
                    .when(command, |d| d.font_family(MONO).text_size(p(11.5)))
                    .child(div().line_clamp(2).text_ellipsis().child(text)),
            )
        })
        .when(!s.skills.is_empty(), |d| {
            let skills: Vec<String> = s.skills.iter().map(|s| format!("/{s}")).collect();
            d.child(
                div()
                    .h(p(SKILLS))
                    .px(p(12.))
                    .truncate()
                    .font_family(MONO)
                    .text_size(p(11.))
                    .line_height(p(20.))
                    .text_color(muted())
                    .child(skills.join(" → ")),
            )
        })
        .children(s.exits().iter().map(|exit| {
            let targets = s.targets(*exit).len();
            let note = match (targets, exit) {
                (0, Exit::No) => "chama você".to_string(),
                (0, _) => "fim".into(),
                (1, _) => String::new(),
                (n, _) => format!("divide em {n}"),
            };
            div()
                .h(p(EXIT))
                .px(p(12.))
                .border_t_1()
                .border_color(line())
                .flex()
                .items_center()
                .justify_between()
                .text_size(p(11.5))
                .text_color(muted())
                .child(s.exit_label(*exit))
                .child(div().mr(p(6.)).text_color(faint()).child(note))
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::model::examples;

    #[test]
    fn the_mouse_finds_what_is_drawn() {
        let flow = examples().remove(0);
        let review = flow.step(3).unwrap();
        let (x, y) = port(review, Exit::No);
        assert_eq!(hit(&flow, (x + 4., y - 3.)), Hit::Port(3, Exit::No));
        assert_eq!(hit(&flow, (review.x + 20., review.y + 20.)), Hit::Step(3));
        let back = links(&flow).into_iter().find(|l| l.back).unwrap();
        assert_eq!(hit(&flow, back.mid), Hit::Link(3, Exit::No, 2));
        assert_eq!(hit(&flow, (-500., -500.)), Hit::Empty);
        // A devolução passa por baixo de tudo que está no caminho.
        assert!(flow.steps.iter().all(|s| back.mid.1 > s.y + height(s)));
    }

    #[test]
    fn fitting_shows_every_step() {
        for flow in examples() {
            let mut b = Board::default();
            b.bounds.set(Bounds::new(point(px(300.), px(80.)), size(px(1400.), px(600.))));
            b.settle(&flow);
            for s in &flow.steps {
                let (x, y) = b.local((s.x, s.y));
                assert!(x >= 0. && y >= 0. && x + WIDTH * b.zoom <= 1400., "{}", s.name);
            }
            let p = point(px(500.), px(300.));
            let before = b.locate(p);
            b.zoom_by(1.2, Some(p));
            let after = b.locate(p);
            assert!((before.0 - after.0).abs() < 0.1 && (before.1 - after.1).abs() < 0.1);
        }
    }
}
