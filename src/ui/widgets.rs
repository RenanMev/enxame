//! Peças pequenas, repetidas pela interface.

use gpui::{
    canvas, div, point, prelude::*, px, rgb, App, Bounds, ClickEvent, Div, ElementId, Hsla,
    PathBuilder, Pixels, SharedString, Stateful, Window,
};
use gpui_component::{tooltip::Tooltip, Icon};

use super::theme::*;
use crate::{harness::Harness, term::Status};

/// O favo é a marca do app e também o sinal de estado de cada tarefa.
pub fn hexagon(size: f32, color: Hsla, filled: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b: Bounds<Pixels>, _, window: &mut Window, _| {
            let inset = if filled { 0. } else { 0.75 };
            let c = b.center();
            let r = size / 2. - inset;
            let mut path =
                if filled { PathBuilder::fill() } else { PathBuilder::stroke(px(1.5)) };
            for i in 0..6 {
                let a = std::f32::consts::FRAC_PI_3 * i as f32 - std::f32::consts::FRAC_PI_2;
                let p = point(c.x + px(r * a.cos()), c.y + px(r * a.sin()));
                if i == 0 { path.move_to(p) } else { path.line_to(p) }
            }
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(size))
    .flex_none()
}

pub fn status_mark(status: Option<Status>) -> impl IntoElement {
    let (color, filled) = match status {
        None => (line_strong(), false),
        Some(Status::Idle) => (muted(), false),
        Some(Status::Working) => (honey(), true),
        Some(Status::NeedsReply) => (coral(), true),
        Some(Status::Done) => (green(), true),
        Some(Status::Exited(_)) => (line_strong(), true),
    };
    hexagon(13., color, filled)
}

pub fn status_label(status: Option<Status>) -> SharedString {
    match status {
        None => "não iniciado".into(),
        Some(Status::Idle) => "à espera".into(),
        Some(Status::Working) => "trabalhando".into(),
        Some(Status::NeedsReply) => "precisa de você".into(),
        Some(Status::Done) => "terminou".into(),
        Some(Status::Exited(0)) => "encerrado".into(),
        Some(Status::Exited(c)) => format!("encerrou com erro {c}").into(),
    }
}

pub fn status_color(status: Option<Status>) -> Hsla {
    match status {
        Some(Status::Working) => honey(),
        Some(Status::NeedsReply) => coral(),
        Some(Status::Done) => green(),
        _ => faint(),
    }
}

pub fn harness_tile(h: &Harness, size: f32) -> Div {
    let color: Hsla = rgb(h.color).into();
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.24))
        .bg(color.opacity(0.17))
        .text_color(color)
        .text_size(px(size * 0.46))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(h.glyph())
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .h(px(32.))
        .px(px(14.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .child(label.into())
}

type Click = dyn Fn(&ClickEvent, &mut Window, &mut App);

pub fn primary(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let on: Box<Click> = Box::new(on);
    button(id, label)
        .bg(honey())
        .text_color(on_honey())
        .hover(|s| s.bg(honey_hover()))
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

pub fn danger(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(id, label)
        .bg(coral())
        .text_color(gpui::rgb(0x2a0f0a))
        .hover(|s| s.opacity(0.9))
        .on_click(on)
}

pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tip: impl Into<SharedString>,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let tip = tip.into();
    div()
        .id(id.into())
        .flex_none()
        .size(px(28.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(muted())
        .hover(|s| s.bg(hover()).text_color(text()))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(icon.into().size(px(15.)))
        .on_click(on)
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

pub fn field_label(label: impl Into<SharedString>) -> Div {
    div().text_size(px(12.5)).text_color(muted()).child(label.into())
}
