//! Peças pequenas, repetidas pela interface.

use gpui::{
    div, point, prelude::*, px, AnyElement, AnyView, App, BoxShadow, ClickEvent, Div, ElementId,
    Hsla, SharedString, Stateful, StyleRefinement, Window,
};
use gpui_component::{tooltip::Tooltip, Icon};
use gpui_kit_assets::IconName as Lucide;

use super::theme::*;
use crate::{
    git::ChangeKind,
    harness::{self, Harness},
    term::{Origin, Status},
};

pub const LOGO: &[u8] = include_bytes!("../../assets/marca.svg");

/// A marca do app: uma abelha cujo corpo são três faixas, os agentes em paralelo.
pub fn logo(size: f32) -> Icon {
    Icon::default().path("marca.svg").size(px(size)).text_color(accent())
}

/// Um ponto: cheio quando há algo a dizer, vazado quando não.
pub fn status_mark(status: Option<Status>) -> impl IntoElement {
    let (color, filled) = match status {
        None => (line_strong(), false),
        Some(Status::Idle) => (faint(), false),
        Some(Status::Working) => (text(), true),
        Some(Status::NeedsReply) => (coral(), true),
        Some(Status::Done) => (green(), true),
        Some(Status::Exited(_)) => (line_strong(), true),
    };
    dot(DOT, color, filled)
}

pub fn dot(size: f32, color: Hsla, filled: bool) -> Div {
    div().flex_none().size(px(size)).rounded_full().map(|d| {
        if filled {
            d.bg(color)
        } else {
            d.border(px(1.5)).border_color(color)
        }
    })
}

pub const DOT: f32 = 8.;

/// O ponto de uma aba, com o que ele quer dizer na dica. A aba precisa ter um id próprio.
pub fn tab_mark(color: Hsla, filled: bool, said: impl Into<SharedString>) -> AnyElement {
    div().id("estado-da-aba").tooltip(tip(said)).child(dot(DOT, color, filled)).into_any_element()
}

/// O estado de um fluxo, que sabe quando terminou. O de um terminal é `origin_label`.
pub fn status_label(status: Option<Status>) -> SharedString {
    match status {
        None => "não iniciado".into(),
        Some(Status::Idle) => "à espera".into(),
        Some(Status::Working) => "trabalhando".into(),
        Some(Status::NeedsReply) => "precisa de você".into(),
        Some(Status::Done) => "terminou".into(),
        Some(Status::Exited(_)) => "encerrado".into(),
    }
}

/// O estado de um terminal, dizendo que sinal levou a ele. Nenhum deles prova que o
/// trabalho acabou, então nenhum diz “terminou”.
pub fn origin_label(origin: Option<Origin>) -> SharedString {
    match origin {
        None => "à espera".into(),
        Some(Origin::Output) => "trabalhando".into(),
        Some(Origin::Question) => "pergunta na tela".into(),
        Some(Origin::Pause { bell: false }) => "pausa estimada".into(),
        Some(Origin::Pause { bell: true }) => "pausa estimada, com campainha".into(),
        Some(Origin::Permission) => "o agente pede permissão".into(),
        Some(Origin::TurnEnd) => "o agente encerrou o turno".into(),
        Some(Origin::Exit(0)) => "encerrado".into(),
        Some(Origin::Exit(c)) => format!("falha do processo, código {c}").into(),
    }
}

/// O mesmo em poucas letras, para as linhas da barra lateral. `None`: nada a destacar.
pub fn origin_badge(origin: Option<Origin>, narrow: bool) -> Option<&'static str> {
    match origin? {
        // A própria pergunta costuma vir logo abaixo.
        Origin::Question => Some("pergunta"),
        Origin::Pause { .. } if narrow => Some("pausa"),
        Origin::Pause { .. } => Some("pausa estimada"),
        Origin::Permission => Some("permissão"),
        Origin::TurnEnd if narrow => Some("turno"),
        Origin::TurnEnd => Some("fim de turno"),
        Origin::Output | Origin::Exit(_) => None,
    }
}

/// O logo do agente, na cor do texto. Um agente criado pela pessoa não tem.
pub fn agent_icon(id: &str) -> Option<Icon> {
    AGENT_ICONS
        .iter()
        .any(|(name, _)| *name == id)
        .then(|| Icon::default().path(format!("agentes/{id}.svg")))
}

/// O mesmo, com um desenho também para o terminal e o fluxo.
pub fn task_icon(id: &str) -> Option<Icon> {
    match id {
        harness::TERMINAL => Some(Icon::new(Lucide::SquareTerminal)),
        harness::FLOW => Some(Icon::new(Lucide::Workflow)),
        _ => agent_icon(id),
    }
}

macro_rules! agent_icons {
    ($($id:literal),*) => {
        pub const AGENT_ICONS: &[(&str, &[u8])] =
            &[$(($id, include_bytes!(concat!("../../assets/agentes/", $id, ".svg")))),*];
    };
}
agent_icons!("claude", "codex", "cursor", "gemini", "copilot", "opencode", "kiro");

pub fn harness_tile(h: &Harness, size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.24))
        .bg(selected())
        .text_color(text())
        .text_size(px(size * 0.42))
        .font_weight(gpui::FontWeight::MEDIUM)
        .flex()
        .items_center()
        .justify_center()
        .map(|d| {
            if h.id == harness::TERMINAL {
                d.child(Icon::new(Lucide::SquareTerminal).size(px(size * 0.66)))
            } else if h.id == harness::FLOW {
                d.child(Icon::new(Lucide::Workflow).size(px(size * 0.66)))
            } else if let Some(icon) = agent_icon(&h.id) {
                d.child(icon.size(px(size * 0.52)))
            } else {
                d.child(h.glyph())
            }
        })
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .h(px(32.))
        .px(px(14.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .active(|s| s.opacity(0.85))
        .tab_index(0)
        .focus_visible(ring)
        .child(label.into())
}

/// Aparece só para quem navega pelo teclado.
pub fn ring(s: StyleRefinement) -> StyleRefinement {
    s.shadow(vec![BoxShadow {
        color: faint(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.5),
        // Por dentro: por fora, a sombra cobriria os botões sem fundo.
        inset: true,
    }])
}

/// O nome do botão e, se houver, o atalho entre parênteses vira uma tecla.
/// Dica com texto livre: nada nele vira tecla.
pub fn plain_tip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| {
        let Some((name, keys)) = text.strip_suffix(')').and_then(|t| t.rsplit_once(" (")) else {
            return Tooltip::new(text.clone()).build(window, cx);
        };
        let (name, keys) = (name.to_string(), keys.to_string());
        Tooltip::element(move |_, _| {
            div().flex().items_center().gap(px(8.)).child(name.clone()).child(keycap(keys.clone()))
        })
        .build(window, cx)
    }
}

pub fn primary(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(id, label)
        .bg(accent())
        .text_color(on_accent())
        .hover(|s| s.bg(accent_hover()))
        .on_click(on)
}

pub fn secondary(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(id, label)
        .border_1()
        .border_color(line_strong())
        .text_color(text())
        .hover(|s| s.bg(hover()))
        .on_click(on)
}

/// Para desistir: sem borda, não disputa com a ação principal.
pub fn quiet(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(id, label).text_color(muted()).hover(|s| s.bg(hover()).text_color(text())).on_click(on)
}

pub fn danger(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(id, label).bg(coral()).text_color(on_accent()).hover(|s| s.opacity(0.9)).on_click(on)
}

pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tip: impl Into<SharedString>,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .size(px(28.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(muted())
        .hover(|s| s.bg(hover()).text_color(text()))
        .active(|s| s.opacity(0.7))
        .tooltip(self::tip(tip))
        .child(icon.into().size(px(15.)))
        .on_click(on)
}

/// Etiqueta com ícone e texto em mono, para pasta e branch.
pub fn path_chip(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    color: Hsla,
    tip: impl Into<SharedString>,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .min_w_0()
        .max_w(px(280.))
        .h(px(24.))
        .px(px(7.))
        .rounded(px(5.))
        .border_1()
        .border_color(line_strong())
        .bg(raised())
        .flex()
        .items_center()
        .gap(px(6.))
        .text_color(color)
        .tooltip(plain_tip(tip))
        .child(icon.into().size(px(13.)).flex_none())
        .child(div().min_w_0().truncate().font_family(MONO).text_size(px(12.)).child(label.into()))
}

pub fn keycap(keys: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .h(px(20.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .bg(hover())
        .text_color(muted())
        .text_size(px(11.))
        .child(keys.into())
}

pub fn stat(added: usize, removed: usize) -> Div {
    div()
        .flex_none()
        .flex()
        .gap(px(6.))
        .font_family(MONO)
        .text_size(px(11.))
        .when(added > 0, |d| d.child(div().text_color(green()).child(format!("+{added}"))))
        .when(removed > 0, |d| d.child(div().text_color(coral()).child(format!("−{removed}"))))
}

/// Uma opção entre várias: só a escolhida tem fundo.
pub fn chip(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .h(px(30.))
        .px(px(10.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .text_size(px(13.))
        .text_color(if on { text() } else { muted() })
        .map(|d| if on { d.bg(selected()) } else { d.hover(|s| s.bg(hover()).text_color(text())) })
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(ring)
}

/// A letra e a cor de um arquivo alterado.
pub fn change_mark(kind: ChangeKind) -> (&'static str, Hsla) {
    match kind {
        ChangeKind::Added | ChangeKind::Untracked => ("A", green()),
        ChangeKind::Modified => ("M", muted()),
        ChangeKind::Deleted => ("D", coral()),
    }
}

pub fn field_label(label: impl Into<SharedString>) -> Div {
    div().text_size(px(12.5)).text_color(muted()).child(label.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::engine::Ended;

    #[test]
    fn each_signal_has_its_own_words() {
        let bell = |bell| origin_label(Some(Origin::Pause { bell })).to_string();
        let texts = [
            origin_label(Some(Origin::Question)).to_string(),
            bell(false),
            Ended::Notice.label().to_string(),
            origin_label(Some(Origin::Exit(2))).to_string(),
            origin_label(Some(Origin::Permission)).to_string(),
            origin_label(Some(Origin::TurnEnd)).to_string(),
            Ended::Passed.label().to_string(),
        ];
        let distinct: std::collections::HashSet<_> = texts.iter().collect();
        assert_eq!(distinct.len(), texts.len(), "{texts:?}");
        assert!(texts[3].contains("código 2"));
        assert!(bell(true).starts_with(&bell(false)), "a campainha é só um detalhe");
    }

    #[test]
    fn a_terminal_never_says_it_finished_or_passed() {
        for origin in [
            Origin::Output,
            Origin::Question,
            Origin::Pause { bell: false },
            Origin::Pause { bell: true },
            Origin::Permission,
            Origin::TurnEnd,
            Origin::Exit(0),
            Origin::Exit(1),
        ] {
            let text = origin_label(Some(origin));
            assert!(!text.contains("terminou") && !text.contains("aprovad"), "{text}");
        }
        for narrow in [true, false] {
            let badge = |o| origin_badge(Some(o), narrow);
            assert_ne!(badge(Origin::Question), badge(Origin::Pause { bell: false }));
            assert_ne!(badge(Origin::Permission), badge(Origin::Question));
            assert_ne!(badge(Origin::TurnEnd), badge(Origin::Pause { bell: false }));
        }
    }
}
