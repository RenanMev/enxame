//! Painel de alterações: arquivos em cima, diff do arquivo embaixo.

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, ClickEvent, Context, FontWeight, SharedString,
};
use gpui_component::{input::Escape, Icon, IconName};
use gpui_kit_assets::IconName as Lucide;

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
                let mut rows = Vec::with_capacity(files.len());
                for (i, f) in files.iter().enumerate() {
                    rows.push({
                        let on = self.changes.selected.as_ref() == Some(&f.path);
                        let (letter, color) = match f.kind {
                            ChangeKind::Added | ChangeKind::Untracked => ("A", green()),
                            ChangeKind::Modified => ("M", muted()),
                            ChangeKind::Deleted => ("D", coral()),
                        };
                        let (dir, name) = match f.path.rsplit_once('/') {
                            Some((d, n)) => (format!("{d}/"), n.to_string()),
                            None => (String::new(), f.path.clone()),
                        };
                        let path = f.path.clone();
                        let task = self.active.unwrap_or_default();
                        let notes = self.delivery.note_count(task, &f.path);
                        // Marca a exceção: o que já está num commit.
                        let committed = self.delivery.is_pending(task, &f.path) == Some(false);
                        let open = f.path.clone();
                        div()
                            .id(("arquivo", i))
                            .group("arquivo")
                            .relative()
                            .tab_index(0)
                            .focus_visible(ring)
                            .flex_none()
                            .h(px(30.))
                            .mx(px(8.))
                            .px(px(10.))
                            .rounded(px(7.))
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
                                    // O nome vem antes do aviso de conflito.
                                    .min_w(px(76.))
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
                            .when(notes > 0, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap(px(3.))
                                        .text_size(px(11.))
                                        .child(Icon::new(Lucide::MessageSquare).size(px(12.)))
                                        .child(notes.to_string()),
                                )
                            })
                            .when(committed, |d| {
                                d.child(
                                    div()
                                        .id(("commitado", i))
                                        .flex_none()
                                        .tooltip(tip("Já está num commit"))
                                        .child(
                                            Icon::new(Lucide::GitCommitHorizontal)
                                                .size(px(13.))
                                                .text_color(faint()),
                                        ),
                                )
                            })
                            .children(self.render_also_in(i, &f.path, cx))
                            .child(stat(f.added, f.removed))
                            .when(f.kind != ChangeKind::Deleted, |d| {
                                d.child(
                                    icon_button(
                                        ("editor", i),
                                        Lucide::SquarePen,
                                        "Abrir no editor (Ctrl Shift Y)",
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.open_in_editor(Some(open.clone()), None, cx)
                                        }),
                                    )
                                    // Por cima dos números, para não tirar espaço do nome.
                                    .absolute()
                                    .right(px(4.))
                                    .size(px(24.))
                                    .bg(selected())
                                    .tab_index(0)
                                    .opacity(0.)
                                    .group_hover("arquivo", |s| s.opacity(1.))
                                    .focus_visible(|s| ring(s).opacity(1.)),
                                )
                            })
                            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                                if e.click_count() == 2 {
                                    this.open_in_editor(Some(path.clone()), None, cx)
                                } else {
                                    this.select_file(path.clone(), cx)
                                }
                            }))
                    });
                }
                let lines = self.changes.lines.clone();
                let widest = lines
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, l)| l.text.chars().count())
                    .map(|(i, _)| i);
                let marks = match (self.active, &self.changes.selected) {
                    (Some(task), Some(file)) => self.delivery.marks(task, file, &lines),
                    _ => Default::default(),
                };
                let list = uniform_list(
                    "diff",
                    lines.len(),
                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|i| diff_row(i, &lines[i], marks.contains_key(&i), cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.diff_scroll)
                .with_width_from_item(widest)
                .with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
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
                            .max_h(gpui::relative(0.34))
                            .overflow_y_scroll()
                            .py(px(4.))
                            .flex()
                            .flex_col()
                            .children(rows),
                    )
                    .children(self.render_notes(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(57.))
                            .m(px(8.))
                            .rounded(px(8.))
                            .overflow_hidden()
                            .bg(sidebar())
                            .child(list),
                    )
                    .into_any_element()
            }
        };

        let form = self.render_delivery_form(cx);
        let writing = form.is_some();
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.escape_delivery(window, cx)))
            .child(
                div()
                    .flex_none()
                    .h(px(40.))
                    .pl(px(18.))
                    .pr(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Alterações"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(faint())
                            .child(summary),
                    )
                    .child(stat(added, removed))
                    .child(div().flex_1())
                    .child(icon_button(
                        "fechar-alteracoes",
                        IconName::Close,
                        "Fechar (Ctrl Shift D)",
                        cx.listener(|this, _, window, cx| this.toggle_changes(window, cx)),
                    )),
            )
            // O rodapé fica embaixo mesmo quando não há lista para preencher o painel.
            .child(form.unwrap_or_else(|| {
                div().flex_1().min_h_0().flex().flex_col().child(body).into_any_element()
            }))
            .children((!writing).then(|| self.render_delivery_footer(cx)).flatten())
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

/// As colunas de uma linha do diff; `lead` entra antes dos números.
fn cells(line: &DiffLine, lead: Option<AnyElement>) -> gpui::Div {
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
                .child(line.text.clone());
        }
        LineKind::Added => (Some(added_bg()), "+", green()),
        LineKind::Removed => (Some(removed_bg()), "−", coral()),
        LineKind::Context => (None, " ", muted()),
    };
    row.when_some(bg, |d, bg| d.bg(bg))
        .children(lead)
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
}

pub(super) fn diff_line(line: &DiffLine) -> AnyElement {
    cells(line, None).into_any_element()
}

/// Uma linha do diff, com o botão de comentar que aparece com o mouse.
fn diff_row(i: usize, line: &DiffLine, noted: bool, cx: &mut Context<Workspace>) -> AnyElement {
    if matches!(line.kind, LineKind::Hunk | LineKind::Note) {
        return diff_line(line);
    }
    let comment = div()
        .id(("comentar", i))
        .flex_none()
        .ml(px(3.))
        .size(px(17.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tab_index(0)
        .hover(|s| s.bg(selected()))
        .focus_visible(|s| ring(s).opacity(1.))
        .when(!noted, |d| d.opacity(0.).group_hover("linha", |s| s.opacity(1.)))
        .child(
            Icon::new(if noted { Lucide::MessageSquare } else { Lucide::MessageSquarePlus })
                .size(px(12.)),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.comment_line(i, window, cx)
        }));
    cells(line, Some(comment.into_any_element()))
        .id(("linha", i))
        .group("linha")
        .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
            if e.click_count() == 2 {
                let line = crate::delivery::line_near(&this.changes.lines, i);
                this.open_in_editor(None, line, cx)
            }
        }))
        .into_any_element()
}
