//! Moldura do app: barra de título, barra lateral, abas e telas vazias.

use gpui::{
    div, prelude::*, px, AnyElement, Context, CursorStyle, FontWeight, MouseButton, MouseMoveEvent,
    MouseUpEvent, Render, SharedString, Window,
};
use gpui_component::{
    input::{MoveDown, MoveUp},
    Icon, IconName, TitleBar,
};
use gpui_kit_assets::IconName as Lucide;

use super::{theme::*, widgets::*, workspace::*};
use crate::{harness::Start, store::Task, term::Status};

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match (self.page, self.active_task()) {
            (Page::Task, Some(t)) => format!("{} · Enxame", t.title),
            _ => "Enxame".into(),
        };
        window.set_window_title(&title);

        let main = match self.page {
            Page::Harnesses => self.render_harnesses(cx),
            Page::Task => self.render_task(cx),
        };
        let show_changes =
            self.changes_open && self.page == Page::Task && self.active_task().is_some();

        div()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .relative()
            .bg(base())
            .text_color(text())
            .font_family(UI_FONT)
            .text_size(px(14.))
            // Com uma janela aberta, só ela responde.
            .when(self.modal.is_none(), |d| {
                d.on_action(cx.listener(|t, _: &NewTask, w, cx| t.open_new_task(None, w, cx)))
                .on_action(cx.listener(|t, _: &AddProject, w, cx| t.open_add_project(w, cx)))
                .on_action(cx.listener(|t, _: &NewShell, w, cx| t.open_shell(w, cx)))
                .on_action(cx.listener(|t, _: &CloseTab, w, cx| {
                    let index = t.active.and_then(|id| t.terminals.get(&id)).map(|s| s.active);
                    if let Some(index) = index.filter(|_| t.page == Page::Task) {
                        t.close_tab(index, w, cx);
                    }
                }))
                .on_action(cx.listener(|t, _: &NextTab, w, cx| t.cycle_tab(1, w, cx)))
                .on_action(cx.listener(|t, _: &PreviousTab, w, cx| t.cycle_tab(-1, w, cx)))
                .on_action(cx.listener(|t, _: &ToggleChanges, w, cx| t.toggle_changes(w, cx)))
                .on_action(cx.listener(|t, _: &ToggleSidebar, _, cx| {
                    t.sidebar_open = !t.sidebar_open;
                    cx.notify();
                }))
                .on_action(cx.listener(|t, _: &ShowHarnesses, w, cx| t.show_harnesses(w, cx)))
                .on_action(cx.listener(|t, _: &NextTask, w, cx| t.step_task(1, w, cx)))
                .on_action(cx.listener(|t, _: &PreviousTask, w, cx| t.step_task(-1, w, cx)))
                .on_action(cx.listener(|t, _: &NextWaiting, w, cx| t.next_waiting(w, cx)))
            })
            .on_action(cx.listener(|t, _: &TogglePalette, w, cx| t.toggle_palette(w, cx)))
            .on_action(cx.listener(|t, _: &CloseModal, w, cx| t.close_modal(w, cx)))
            .on_action(cx.listener(|t, _: &Submit, w, cx| t.submit(w, cx)))
            .on_action(cx.listener(|t, _: &Quit, w, cx| t.quit(w, cx)))
            // O campo de busca da paleta não usa as setas verticais; a lista usa.
            .capture_action(cx.listener(|t, _: &MoveUp, _, cx| {
                if t.move_palette(-1, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|t, _: &MoveDown, _, cx| {
                if t.move_palette(1, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|t, _: &gpui_component::input::Escape, w, cx| {
                if t.modal.is_some() {
                    t.close_modal(w, cx);
                    cx.stop_propagation();
                }
            }))
            .when(self.dragging.is_some(), |d| {
                d.cursor(CursorStyle::ResizeLeftRight)
                    .on_mouse_move(cx.listener(|t, e: &MouseMoveEvent, window, cx| {
                        let x = f32::from(e.position.x);
                        let width = f32::from(window.viewport_size().width);
                        match t.dragging {
                            Some(Divider::Sidebar) => t.sidebar_width = x.clamp(200., 420.),
                            Some(Divider::Changes) => {
                                t.changes_width = (width - x).clamp(300., (width * 0.6).max(300.))
                            }
                            None => {}
                        }
                        cx.notify();
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|t, _: &MouseUpEvent, _, cx| {
                            t.dragging = None;
                            cx.notify();
                        }),
                    )
            })
            .child(self.render_title_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(self.sidebar_open, |d| {
                        d.child(self.render_sidebar(cx)).child(divider(Divider::Sidebar, cx))
                    })
                    .child(div().flex_1().min_w_0().h_full().child(main))
                    .when(show_changes, |d| {
                        d.child(divider(Divider::Changes, cx)).child(self.render_changes(cx))
                    }),
            )
            .children(self.render_modal(cx))
            .children(self.render_toast())
    }
}

impl Workspace {
    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.active_task().filter(|_| self.page == Page::Task);
        let project = task.and_then(|t| self.project(t.project_id)).map(|p| p.name.clone());
        TitleBar::new()
            .on_close_window(cx.listener(|this, _, window, cx| this.quit(window, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pr(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .child(hexagon(14., honey(), true))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Enxame"))
                    .children(project.map(|p| {
                        div().ml(px(8.)).text_color(faint()).child(p)
                    }))
                    .children(task.and_then(|t| t.branch.clone()).map(|b| {
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_color(faint())
                            .child(Icon::new(Lucide::GitBranch).size(px(13.)))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(MONO)
                                    .text_size(px(12.))
                                    .child(b),
                            )
                    }))
                    .child(div().flex_1())
                    .child(icon_button(
                        "paleta",
                        IconName::Search,
                        "Buscar (Ctrl Shift P)",
                        cx.listener(|this, _, window, cx| this.toggle_palette(window, cx)),
                    ))
                    .when(task.is_some(), |d| {
                        d.child(
                            icon_button(
                                "alteracoes",
                                Lucide::GitCompare,
                                "Alterações (Ctrl Shift D)",
                                cx.listener(|this, _, window, cx| this.toggle_changes(window, cx)),
                            )
                            .when(self.changes_open, |d| d.text_color(honey())),
                        )
                    }),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = self
            .tasks
            .iter()
            .filter(|t| matches!(self.status(t.id, cx), Some(Status::NeedsReply | Status::Done)))
            .count();
        let groups = self.projects.iter().map(|p| {
            let id = p.id;
            let tasks: Vec<_> = self
                .tasks
                .iter()
                .filter(|t| t.project_id == id)
                .map(|t| self.render_task_row(t, cx))
                .collect();
            let empty = tasks.is_empty();
            let group = SharedString::from(format!("grupo-{id}"));
            div()
                .flex()
                .flex_col()
                .pb(px(12.))
                .child(
                    div()
                        .group(group.clone())
                        .h(px(30.))
                        .pl(px(16.))
                        .pr(px(8.))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(muted())
                                .child(p.name.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .opacity(0.)
                                .group_hover(group, |s| s.opacity(1.))
                                .when(empty, |d| {
                                    d.child(icon_button(
                                        ("fechar-projeto", id as u64),
                                        IconName::Close,
                                        "Tirar da lista",
                                        cx.listener(move |this, _, _, cx| {
                                            this.remove_project(id, cx)
                                        }),
                                    ))
                                })
                                .child(icon_button(
                                    ("nova-em", id as u64),
                                    IconName::Plus,
                                    "Nova tarefa neste projeto",
                                    cx.listener(move |this, _, window, cx| {
                                        this.open_new_task(Some(id), window, cx)
                                    }),
                                )),
                        ),
                )
                .children(tasks)
                .when(empty, |d| {
                    d.child(
                        div()
                            .px(px(16.))
                            .py(px(4.))
                            .text_size(px(12.5))
                            .text_color(faint())
                            .child("Nenhuma tarefa"),
                    )
                })
        }).collect::<Vec<_>>();

        let footer_item = |id: &'static str, icon: Icon, label: &'static str| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(8.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(13.))
                .text_color(muted())
                .cursor_pointer()
                .hover(|s| s.bg(hover()).text_color(text()))
                .child(icon.size(px(15.)))
                .child(label)
        };

        div()
            .w(px(self.sidebar_width))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(side())
            .when(self.projects.is_empty(), |d| d.child(div().h(px(10.))))
            .when(!self.projects.is_empty(), |d| d.child(
                div().p(px(10.)).child(
                    primary(
                        "nova-tarefa",
                        "Nova tarefa",
                        cx.listener(|this, _, window, cx| this.open_new_task(None, window, cx)),
                    )
                    .w_full()
                    .justify_center(),
                ),
            ))
            .when(waiting > 0, |d| {
                d.child(
                    div()
                        .id("esperando")
                        .mx(px(10.))
                        .mb(px(8.))
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.5))
                        .text_color(text())
                        .bg(raised())
                        .cursor_pointer()
                        .hover(|s| s.bg(selected()))
                        .child(if waiting == 1 {
                            "1 agente espera você".to_string()
                        } else {
                            format!("{waiting} agentes esperam você")
                        })
                        .child(Icon::new(IconName::ArrowRight).size(px(13.)).text_color(muted()))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.next_waiting(window, cx)),
                        ),
                )
            })
            .child(
                div()
                    .id("tarefas")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(groups),
            )
            .child(
                div()
                    .p(px(8.))
                    .border_t_1()
                    .border_color(line())
                    .flex()
                    .flex_col()
                    .child(
                        footer_item(
                            "abrir-projeto",
                            Icon::new(Lucide::FolderPlus),
                            "Abrir projeto",
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_add_project(window, cx)),
                        ),
                    )
                    .child(
                        footer_item("agentes-link", Icon::new(IconName::Bot), "Agentes")
                            .when(self.page == Page::Harnesses, |d| {
                                d.bg(selected()).text_color(text())
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_harnesses(window, cx)),
                            ),
                    ),
            )
    }

    fn render_task_row(&self, task: &Task, cx: &mut Context<Self>) -> AnyElement {
        let id = task.id;
        let on = self.active == Some(id) && self.page == Page::Task;
        let status = self.status(id, cx);
        let harness = self.harness(&task.harness);
        let (added, removed) = self.totals.get(&id).copied().unwrap_or_default();
        let group = SharedString::from(format!("tarefa-{id}"));
        div()
            .id(("tarefa", id as u64))
            .group(group.clone())
            .relative()
            .mx(px(6.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(7.))
            .flex()
            .gap(px(10.))
            .cursor_pointer()
            .when(on, |d| d.bg(selected()))
            .when(!on, |d| d.hover(|s| s.bg(hover())))
            .child(div().pt(px(3.)).child(status_mark(status)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.5))
                            .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(task.title.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .text_color(faint())
                            .child(div().flex_none().child(harness.name.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(status_color(status))
                                    .child(status_label(status)),
                            )
                            .child(stat(added, removed)),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top(px(4.))
                    .right(px(4.))
                    .rounded(px(6.))
                    .bg(if on { selected() } else { hover() })
                    .opacity(0.)
                    .group_hover(group, |s| s.opacity(1.))
                    .child(icon_button(
                        ("remover-tarefa", id as u64),
                        IconName::Delete,
                        "Remover tarefa",
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.ask_remove_task(id, window, cx)
                        }),
                    )),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.select_task(id, window, cx)))
            .into_any_element()
    }

    fn render_task(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(task) = self.active_task() else { return self.render_welcome(cx) };
        let set = self.terminals.get(&task.id);
        let status = self.status(task.id, cx);
        let has_agent = status.is_some();
        let current = self.active_tab();
        let on_agent = current.is_some_and(|t| t.agent);

        let tabs = set.into_iter().flat_map(|s| s.tabs.iter().enumerate()).map(|(i, tab)| {
            let on = set.is_some_and(|s| s.active == i);
            let label: SharedString = if tab.agent {
                self.harness(&task.harness).name.into()
            } else {
                tab.label.clone()
            };
            let group = SharedString::from(format!("aba-{i}"));
            div()
                .id(("aba", i))
                .group(group.clone())
                .h_full()
                .pl(px(14.))
                .pr(px(6.))
                .flex()
                .items_center()
                .gap(px(6.))
                .border_r_1()
                .border_color(line())
                .text_size(px(12.5))
                .text_color(if on { text() } else { muted() })
                .when(on, |d| d.bg(base()))
                .cursor_pointer()
                .hover(|s| s.text_color(text()))
                .child(label)
                .child(
                    div()
                        .when(!on, |d| d.opacity(0.).group_hover(group, |s| s.opacity(1.)))
                        .child(
                            icon_button(
                                ("fechar-aba", i),
                                IconName::Close,
                                "Fechar (Ctrl Shift W)",
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_tab(i, window, cx)
                                }),
                            )
                            .size(px(22.)),
                        ),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.select_tab(i, window, cx)))
        }).collect::<Vec<_>>();

        let id = task.id;
        let can_resume = !self.harness(&task.harness).resume_args.is_empty();
        let restart = |cx: &mut Context<Self>| {
            div()
                .flex()
                .gap(px(8.))
                .when(can_resume, |d| {
                    d.child(primary(
                        "retomar",
                        "Retomar conversa",
                        cx.listener(move |this, _, window, cx| {
                            this.start_agent(id, Start::Resume, window, cx)
                        }),
                    ))
                })
                .child(secondary(
                    "do-zero",
                    "Começar do zero",
                    cx.listener(move |this, _, window, cx| {
                        this.start_agent(id, Start::New { prompt: "" }, window, cx)
                    }),
                ))
        };

        let body = match current {
            Some(tab) => div()
                .size_full()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().child(tab.view.clone()))
                .when(on_agent && matches!(status, Some(Status::Exited(_))), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px(px(16.))
                            .py(px(12.))
                            .border_t_1()
                            .border_color(line())
                            .bg(side())
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(13.))
                            .text_color(muted())
                            .child(format!("O agente foi {}.", match status {
                                Some(Status::Exited(0)) | None => "encerrado".to_string(),
                                Some(Status::Exited(c)) => format!("encerrado com erro {c}"),
                                _ => String::new(),
                            }))
                            .child(restart(cx)),
                    )
                })
                .into_any_element(),
            None => center()
                .child(harness_tile(&self.harness(&task.harness), 44.))
                .child(
                    div()
                        .mt(px(4.))
                        .text_size(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(task.title.clone()),
                )
                .child(
                    div()
                        .mb(px(8.))
                        .text_size(px(13.5))
                        .text_color(muted())
                        .child("O agente está parado. O trabalho dele continua na pasta."),
                )
                .child(restart(cx))
                .into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .bg(side())
                    .border_b_1()
                    .border_color(line())
                    .children(tabs)
                    .when(!has_agent && set.is_some(), |d| {
                        d.child(
                            div()
                                .id("reabrir-agente")
                                .px(px(14.))
                                .text_size(px(12.5))
                                .text_color(honey())
                                .cursor_pointer()
                                .child("Reabrir agente")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.start_agent(id, Start::Resume, window, cx)
                                })),
                        )
                    })
                    .child(div().ml(px(6.)).child(icon_button(
                        "novo-terminal",
                        IconName::Plus,
                        "Novo terminal (Ctrl Shift T)",
                        cx.listener(|this, _, window, cx| this.open_shell(window, cx)),
                    ))),
            )
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        let no_projects = self.projects.is_empty();
        let (title, text) = if no_projects {
            (
                "Vários agentes, uma janela",
                "Abra a pasta de um projeto. Cada tarefa ganha um agente e uma cópia do código \
                 com branch própria, então um não atrapalha o outro.",
            )
        } else {
            ("Nenhuma tarefa aberta", "Descreva o que precisa ser feito e escolha quem faz.")
        };
        center()
            .child(comb())
            .child(
                div()
                    .mt(px(14.))
                    .text_size(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .mb(px(10.))
                    .max_w(px(430.))
                    .text_center()
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .text_color(muted())
                    .child(text),
            )
            .child(if no_projects {
                primary(
                    "abrir-primeiro",
                    "Abrir projeto",
                    cx.listener(|this, _, window, cx| this.open_add_project(window, cx)),
                )
            } else {
                primary(
                    "criar-primeira",
                    "Nova tarefa",
                    cx.listener(|this, _, window, cx| this.open_new_task(None, window, cx)),
                )
            })
            .into_any_element()
    }

    fn render_toast(&self) -> Option<AnyElement> {
        let toast = self.toast.clone()?;
        Some(
            div()
                .absolute()
                .bottom(px(20.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .max_w(px(560.))
                        .px(px(16.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if toast.error { coral() } else { line_strong() })
                        .bg(raised())
                        .shadow_lg()
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .child(toast.text),
                )
                .into_any_element(),
        )
    }
}

fn center() -> gpui::Div {
    div()
        .size_full()
        .bg(base())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
}

/// Três favos encostados: a marca, maior.
fn comb() -> impl IntoElement {
    let cell = |x: f32, y: f32, color, filled| {
        div().absolute().left(px(x)).top(px(y)).child(hexagon(34., color, filled))
    };
    div()
        .relative()
        .w(px(66.))
        .h(px(62.))
        .child(cell(16., 0., honey(), true))
        .child(cell(0., 28., line_strong(), true))
        .child(cell(32., 28., honey(), false))
}

fn divider(which: Divider, cx: &mut Context<Workspace>) -> impl IntoElement {
    div()
        .id(match which {
            Divider::Sidebar => "divisor-lateral",
            Divider::Changes => "divisor-alteracoes",
        })
        .relative()
        .flex_none()
        .w(px(1.))
        .h_full()
        .bg(line())
        .child(
            div()
                .id("pega")
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(-3.))
                .w(px(7.))
                .cursor(CursorStyle::ResizeLeftRight)
                .occlude()
                .hover(|s| s.bg(honey().opacity(0.35)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.dragging = Some(which);
                        cx.notify();
                    }),
                ),
        )
}
