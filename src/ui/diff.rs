//! Painel de alterações: arquivos em cima, diff do arquivo embaixo.

use gpui::{div, prelude::*, px, uniform_list, AnyElement, Context, FontWeight, SharedString};
use gpui_component::IconName;

use super::{theme::*, widgets::*, workspace::*};
use crate::git::{ChangeKind, DiffLine, LineKind};

impl Workspace {
    pub fn render_changes(&self, cx: &mut Context<Self>) -> AnyElement {
        let files = self.changes.files.as_ref();
        let summary = match files {
            Some(Ok(f)) if f.len() == 1 => "1 arquivo".to_string(),
            Some(Ok(f)) if !f.is_empty() => format!("{} arquivos", f.len()),
            _ => String::new(),
        };
        let (added, removed) =
            self.active.and_then(|id| self.totals.get(&id)).copied().unwrap_or_default();

        let body = match files {
            None => message("Lendo as alterações…"),
            Some(Err(e)) => message(e.clone()),
            Some(Ok(f)) if f.is_empty() => {
                message("Nada mudou ainda. As alterações do agente aparecem aqui.")
            }
            Some(Ok(files)) => {
                let rows = files.iter().enumerate().map(|(i, f)| {
                    let on = self.changes.selected.as_ref() == Some(&f.path);
                    let (letter, color) = match f.kind {
                        ChangeKind::Added | ChangeKind::Untracked => ("A", green()),
                        ChangeKind::Modified => ("M", honey()),
                        ChangeKind::Deleted => ("D", coral()),
                    };
                    let (dir, name) = match f.path.rsplit_once('/') {
                        Some((d, n)) => (format!("{d}/"), n.to_string()),
                        None => (String::new(), f.path.clone()),
                    };
                    let path = f.path.clone();
                    div()
                        .id(("arquivo", i))
                        .flex_none()
                        .h(px(28.))
                        .px(px(14.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(12.5))
                        .cursor_pointer()
                        .when(on, |d| d.bg(selected()))
                        .when(!on, |d| d.hover(|s| s.bg(hover())))
                        .child(
                            div()
                                .w(px(10.))
                                .font_family(MONO)
                                .text_size(px(11.5))
                                .text_color(color)
                                .child(letter),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .overflow_hidden()
                                .child(div().flex_none().child(name))
                                .child(
                                    div()
                                        .ml(px(8.))
                                        .min_w_0()
                                        .truncate()
                                        .text_color(faint())
                                        .child(dir),
                                ),
                        )
                        .child(stat(f.added, f.removed))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_file(path.clone(), cx)
                        }))
                });
                let lines = self.changes.lines.clone();
                let widest = lines
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, l)| l.text.chars().count())
                    .map(|(i, _)| i);
                let list = uniform_list("diff", lines.len(), move |range, _, _| {
                    range.map(|i| diff_line(&lines[i])).collect::<Vec<_>>()
                })
                .track_scroll(&self.diff_scroll)
                .with_width_from_item(widest)
                .with_horizontal_sizing_behavior(
                    gpui::ListHorizontalSizingBehavior::Unconstrained,
                )
                .size_full()
                .py(px(6.));
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("arquivos")
                            .flex_none()
                            .max_h(px(224.))
                            .overflow_y_scroll()
                            .py(px(4.))
                            .flex()
                            .flex_col()
                            .children(rows),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .border_t_1()
                            .border_color(line())
                            .bg(base())
                            .child(list),
                    )
                    .into_any_element()
            }
        };

        div()
            .w(px(self.changes_width))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(side())
            .child(
                div()
                    .flex_none()
                    .h(px(40.))
                    .pl(px(14.))
                    .pr(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(line())
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Alterações"),
                    )
                    .child(div().text_size(px(12.)).text_color(faint()).child(summary))
                    .child(stat(added, removed))
                    .child(div().flex_1())
                    .child(icon_button(
                        "fechar-alteracoes",
                        IconName::Close,
                        "Fechar (Ctrl Shift D)",
                        cx.listener(|this, _, window, cx| this.toggle_changes(window, cx)),
                    )),
            )
            .child(body)
            .into_any_element()
    }
}

fn message(text: impl Into<SharedString>) -> AnyElement {
    div()
        .p(px(18.))
        .text_size(px(13.))
        .line_height(px(20.))
        .text_color(muted())
        .child(text.into())
        .into_any_element()
}

fn diff_line(line: &DiffLine) -> AnyElement {
    let number = |n: Option<u32>| {
        div()
            .flex_none()
            .w(px(38.))
            .text_right()
            .text_color(faint())
            .child(n.map(|n| n.to_string()).unwrap_or_default())
    };
    let row = div()
        .h(px(19.))
        .min_w_full()
        .flex()
        .items_center()
        .font_family(MONO)
        .font_features(gpui::FontFeatures::disable_ligatures())
        .text_size(px(12.))
        .whitespace_nowrap();
    let (bg, sign, color) = match line.kind {
        LineKind::Hunk | LineKind::Note => {
            return row
                .px(px(14.))
                .text_color(faint())
                .font_family(UI_FONT)
                .child(line.text.clone())
                .into_any_element();
        }
        LineKind::Added => (Some(added_bg()), "+", green()),
        LineKind::Removed => (Some(removed_bg()), "−", coral()),
        LineKind::Context => (None, " ", muted()),
    };
    row.when_some(bg, |d, bg| d.bg(bg))
        .child(number(line.old))
        .child(number(line.new))
        .child(div().flex_none().w(px(24.)).text_center().text_color(color).child(sign))
        .child(
            div()
                .flex_none()
                .pr(px(16.))
                .text_color(if bg.is_some() { text() } else { muted() })
                .child(line.text.clone()),
        )
        .into_any_element()
}
