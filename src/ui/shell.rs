//! Moldura do app: barra de título, barra lateral, abas e telas vazias.

use std::time::Duration;

use gpui::{
    div, prelude::*, px, AnimationExt, AnyElement, ClickEvent, Context, CursorStyle, ExternalPaths,
    FontWeight, KeyDownEvent, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Render, SharedString, Window,
};
use gpui_component::{
    input::{Input, MoveDown, MoveUp},
    Icon, IconName, TitleBar,
};
use gpui_kit_assets::IconName as Lucide;

use super::{
    compare::CompareGroup,
    delivery::{CommitChanges, OpenInEditor},
    issues::FromIssue,
    motion,
    prefs::Prefs,
    prompts::SavedPrompts,
    theme::*,
    widgets::*,
    workspace::*,
};
use crate::{
    harness::{self, Start},
    store::{Project, Task},
    term::Status,
};

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match (self.page, self.active_task()) {
            (Page::Task, Some(t)) => format!("{} · Enxame", t.title),
            _ => "Enxame".into(),
        };
        window.set_window_title(&title);
        self.sync_panels(window, cx);

        let main = match self.page {
            Page::Harnesses => self.render_harnesses(cx),
            Page::Flows => self.render_flows(cx),
            Page::Compare => self.render_compare(cx),
            Page::Kanban => self.render_board(window.is_window_active(), cx),
            Page::Task => self.render_task(cx),
        };
        let show_changes =
            self.changes_open && self.page == Page::Task && self.active_task().is_some();

        let sidebar_now = if self.sidebar_open { self.sidebar_width } else { 0. };
        let room = (f32::from(window.viewport_size().width) - sidebar_now - 300.).max(200.);

        div()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .size_full()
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
                    .on_action(cx.listener(|t, _: &StartRalph, w, cx| t.open_ralph(w, cx)))
                    .on_action(cx.listener(|t, _: &CloseTab, w, cx| {
                        let index = t.active.and_then(|id| t.terminals.get(&id)).map(|s| s.active);
                        // Com o quadro do fluxo à frente, não há aba para fechar.
                        let shown = t.page == Page::Task && t.active_tab().is_some();
                        if let Some(index) = index.filter(|_| shown) {
                            t.close_tab(index, w, cx);
                        }
                    }))
                    .on_action(cx.listener(|t, _: &NextTab, w, cx| t.cycle_tab(1, w, cx)))
                    .on_action(cx.listener(|t, _: &PreviousTab, w, cx| t.cycle_tab(-1, w, cx)))
                    .on_action(cx.listener(|t, _: &ToggleChanges, w, cx| t.toggle_changes(w, cx)))
                    .on_action(cx.listener(|t, _: &CommitChanges, w, cx| t.commit_shortcut(w, cx)))
                    .on_action(
                        cx.listener(|t, _: &OpenInEditor, _, cx| t.open_in_editor(None, None, cx)),
                    )
                    .on_action(cx.listener(|t, _: &ToggleSidebar, _, cx| {
                        t.sidebar_open = !t.sidebar_open;
                        t.sidebar_reopened = true;
                        cx.notify();
                    }))
                    .on_action(cx.listener(|t, _: &ShowHarnesses, w, cx| t.show_harnesses(w, cx)))
                    .on_action(cx.listener(|t, _: &ShowFlows, w, cx| t.show_flows(w, cx)))
                    .on_action(cx.listener(|t, _: &NextTask, w, cx| t.step_task(1, w, cx)))
                    .on_action(cx.listener(|t, _: &PreviousTask, w, cx| t.step_task(-1, w, cx)))
                    .on_action(cx.listener(|t, _: &NextWaiting, w, cx| t.next_waiting(w, cx)))
                    .on_action(cx.listener(|t, a: &JumpTask, w, cx| t.jump_task(a.0, w, cx)))
                    .on_action(cx.listener(|t, _: &OpenFolder, _, cx| t.open_folder(cx)))
                    .on_action(cx.listener(|t, _: &CompareGroup, w, cx| t.compare_active(w, cx)))
                    .on_action(cx.listener(|t, _: &ShowCommands, w, cx| t.open_commands(w, cx)))
                    .on_action(cx.listener(|t, _: &ArchiveTask, w, cx| {
                        if let Some(id) = t.active {
                            t.ask_archive(id, w, cx);
                        }
                    }))
                    .on_action(cx.listener(|t, _: &super::attention::ToggleQueue, w, cx| {
                        t.toggle_queue(w, cx)
                    }))
                    .on_action(cx.listener(|t, _: &RenameTask, w, cx| {
                        if let Some(id) = t.active {
                            t.start_rename(id, w, cx);
                        }
                    }))
                    .on_action(cx.listener(|t, _: &RemoveTask, w, cx| {
                        if let Some(id) = t.active {
                            t.ask_remove_task(id, w, cx);
                        }
                    }))
                    // Só com o foco na própria janela: num terminal ou campo, Enter é deles.
                    .on_key_down(cx.listener(|t, e: &KeyDownEvent, w, cx| {
                        let plain = e.keystroke.key == "enter" && !e.keystroke.modifiers.modified();
                        if plain && !e.is_held && t.focus.is_focused(w) {
                            t.press_main(w, cx);
                        }
                    }))
                    .map(|d| self.listen_panels(d, cx))
            })
            .on_modifiers_changed(cx.listener(|t, e: &ModifiersChangedEvent, _, cx| {
                let m = e.modifiers;
                let on = m.alt && !m.control && !m.shift && !m.platform;
                if t.numbering != on {
                    t.numbering = on;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|t, _: &TogglePalette, w, cx| {
                if matches!(t.modal, None | Some(super::modals::Modal::Palette(_))) {
                    t.toggle_palette(w, cx)
                }
            }))
            .on_action(cx.listener(|t, _: &FromIssue, w, cx| t.open_issues(w, cx)))
            .on_action(cx.listener(|t, _: &SavedPrompts, w, cx| t.toggle_prompts(w, cx)))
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
                } else if t.renaming.is_some() {
                    t.finish_rename(false, true, w, cx);
                    cx.stop_propagation();
                } else if t.leave_archive_search(w, cx) {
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
            .child(
                div()
                    .size_full()
                    .flex()
                    .when(self.sidebar_open, |d| {
                        d.child(self.render_sidebar(window.is_window_active(), cx))
                            .child(divider(Divider::Sidebar, cx))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(self.render_top(cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .child(div().flex_1().min_w_0().h_full().child(main))
                                    .when(show_changes, |d| {
                                        // Numa janela estreita o painel cede antes do terminal.
                                        d.child(divider(Divider::Changes, cx)).child(
                                            div()
                                                .flex_none()
                                                .h_full()
                                                .w(px(self.changes_width.min(room)))
                                                .overflow_hidden()
                                                .child(motion::slide(
                                                    "abre-alteracoes",
                                                    32.,
                                                    self.changes_opened.is_some_and(|t| {
                                                        t.elapsed() < Duration::from_millis(400)
                                                    }),
                                                    self.render_changes(cx),
                                                )),
                                        )
                                    }),
                            ),
                    ),
            )
            .children(self.render_open_ask(cx))
            .children(self.render_modal(cx))
            .children(self.render_toast(cx))
    }
}

impl Workspace {
    /// Abas à esquerda, branch e botões à direita, tudo na barra que move a janela.
    fn render_top(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.active_task().filter(|_| self.page == Page::Task);
        let folder = task.and_then(|t| {
            let project = self.project(t.project_id)?;
            Some((harness::shorten_home(&project.path), harness::shorten_home(&t.dir)))
        });
        let bar = TitleBar::new()
            .window_controls(!(self.sidebar_open && controls_on_left(cx)))
            .h(px(TOP))
            .pl(px(12.))
            .border_0()
            .bg(base())
            .on_close_window(cx.listener(|this, _, window, cx| this.quit(window, cx)))
            .child(
                // Solto do fluxo: a barra não encolhe, e abas demais empurrariam os
                // botões da janela para fora da tela.
                div()
                    .absolute()
                    .inset_0()
                    .pr(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(!self.sidebar_open, |d| {
                        d.child(still().child(icon_button(
                            "mostrar-barra",
                            IconName::PanelLeftOpen,
                            "Barra lateral (Ctrl Shift B)",
                            cx.listener(|this, _, _, cx| {
                                this.sidebar_open = true;
                                this.sidebar_reopened = true;
                                cx.notify();
                            }),
                        )))
                    })
                    .children(task.map(|t| {
                        self.render_flow_tabs(t.id, cx).unwrap_or_else(|| self.render_tabs(t, cx))
                    }))
                    .when(self.page == Page::Flows, |d| d.child(self.render_flow_list(cx)))
                    .when(self.page == Page::Compare, |d| d.child(self.compare_title(cx)))
                    .when(self.page == Page::Kanban, |d| d.child(self.board_title(cx)))
                    .child(div().flex_1())
                    .when(!self.sidebar_open, |d| {
                        let n = self.waiting(cx);
                        d.when(n > 0, |d| {
                            d.child(
                                still().child(
                                    chip("esperando", false)
                                        .gap(px(8.))
                                        .text_color(text())
                                        .child(dot(DOT, coral(), true))
                                        .child(format!("{n} esperando você"))
                                        .tooltip(tip("Ir para o próximo (Ctrl Shift J)"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.next_waiting(window, cx)
                                        })),
                                ),
                            )
                        })
                    })
                    // A pasta do projeto, não a do worktree, que fica na dica.
                    .children(folder.map(|(shown, real)| {
                        path_chip("pasta", IconName::Folder, shown, text(), real)
                    }))
                    .children(
                        task.and_then(|t| t.branch.clone())
                            .map(|b| path_chip("branch", Lucide::GitBranch, b.clone(), green(), b)),
                    )
                    .children(
                        task.and_then(|t| self.render_conflict_chip(t.id, cx))
                            .map(|chip| still().child(chip)),
                    )
                    .children(task.and_then(|t| self.port_chip(t.id, cx)))
                    .children(self.compare_top_button(cx).map(|b| still().child(b)))
                    .when(task.is_some(), |d| {
                        d.child(
                            still().child(
                                icon_button(
                                    "alteracoes",
                                    Lucide::GitCompare,
                                    "Alterações (Ctrl Shift D)",
                                    cx.listener(|this, _, window, cx| {
                                        this.toggle_changes(window, cx)
                                    }),
                                )
                                .when(self.changes_open, |d| d.bg(selected()).text_color(text())),
                            ),
                        )
                    }),
            );
        div().id("topo").flex_none().child(bar)
    }

    fn render_sidebar(&self, awake: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let live: Vec<_> = self
            .ordered_tasks()
            .into_iter()
            .filter(|id| {
                matches!(
                    self.status(*id, cx),
                    Some(Status::Working | Status::NeedsReply | Status::Done)
                )
            })
            .collect();
        let mut extra = 0.;
        let active: Vec<_> = live
            .iter()
            .filter_map(|id| self.task(*id))
            .map(|t| {
                let row = self.render_task_row(t, true, false, awake, cx);
                let (item, height) = self.render_active_item(t, row, cx);
                extra += height;
                item
            })
            .collect();
        let projects: Vec<_> =
            self.projects.iter().map(|p| self.render_project(p, awake, cx)).collect();

        let controls = controls_on_left(cx);
        let content = div()
            .id("barra-lateral")
            .relative()
            .size_full()
            .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(hover()))
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                this.drop_projects(dropped.paths(), cx)
            }))
            .flex()
            .flex_col()
            .child(
                div().id("topo-lateral").flex_none().child(
                    TitleBar::new()
                        .window_controls(controls)
                        .on_close_window(cx.listener(|this, _, window, cx| this.quit(window, cx)))
                        .h(px(TOP))
                        .pl(px(if controls { 6. } else { 18. }))
                        .pr(px(10.))
                        .border_0()
                        .bg(sidebar())
                        .child(
                            div()
                                .flex_1()
                                .when(controls, |d| d.pl(px(10.)))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(logo(19.))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child("Enxame"),
                                )
                                .when(!self.projects.is_empty(), |d| {
                                    d.child(still().child(icon_button(
                                        "nova-tarefa",
                                        IconName::Plus,
                                        "Novo terminal (Ctrl Shift N)",
                                        cx.listener(|this, _, window, cx| {
                                            this.open_new_task(None, window, cx)
                                        }),
                                    )))
                                }),
                        ),
                ),
            )
            .child(
                div().px(px(8.)).pt(px(4.)).pb(px(10.)).child(
                    sidebar_link("buscar", Icon::new(IconName::Search), "Buscar")
                        .child(div().flex_1())
                        .child(div().text_size(px(11.)).text_color(faint()).child("Ctrl Shift P"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.toggle_palette(window, cx)),
                        ),
                ),
            )
            .child(
                div()
                    .id("tarefas")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pb(px(16.))
                    .child(motion::reveal(
                        "ativos",
                        SECTION + rows_height(active.len()) + extra + 14.,
                        !active.is_empty(),
                        div()
                            .child(
                                section("Ativos").child(
                                    div()
                                        .pr(px(8.))
                                        .text_color(faint())
                                        .child(active.len().to_string()),
                                ),
                            )
                            .child(row_list(active)),
                    ))
                    .child(section("Projetos").child(icon_button(
                        "abrir-projeto",
                        Icon::new(Lucide::FolderPlus),
                        "Abrir projeto (Ctrl Shift O)",
                        cx.listener(|this, _, window, cx| this.open_add_project(window, cx)),
                    )))
                    .children(projects)
                    .children(self.render_archived(cx)),
            )
            .child(self.render_usage(cx))
            .child(
                div()
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(GAP))
                    .child(
                        sidebar_link("fluxos-link", Icon::new(Lucide::Workflow), "Fluxos")
                            .when(self.page == Page::Flows, |d| d.bg(selected()).text_color(text()))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_flows(window, cx)),
                            ),
                    )
                    .child(
                        sidebar_link("agentes-link", Icon::new(IconName::Bot), "Agentes")
                            .when(self.page == Page::Harnesses, |d| {
                                d.bg(selected()).text_color(text())
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_harnesses(window, cx)),
                            ),
                    ),
            );

        // A largura muda de uma vez: animá-la redimensionaria o terminal do agente
        // a cada quadro. Só o conteúdo desliza.
        div().w(px(self.sidebar_width)).flex_none().h_full().overflow_hidden().bg(sidebar()).child(
            content.with_spring("deslize", motion::arrive(self.sidebar_reopened), |d, t| {
                d.left(px(-32. * (1. - t))).opacity(t.clamp(0., 1.))
            }),
        )
    }

    /// Cabeçalho que recolhe e, abaixo, os terminais do projeto.
    fn render_project(&self, project: &Project, awake: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = project.id;
        let tasks = self.tasks_in(id);
        let count = tasks.len();
        let open = !self.collapsed.contains(&id);
        let group = SharedString::from(format!("grupo-{id}"));
        let rows: Vec<_> = tasks
            .into_iter()
            .map(|(t, helper)| self.render_task_row(t, false, helper, awake, cx))
            .collect();
        // Um projeto vazio já oferece os próximos passos.
        let rows = if count > 0 {
            rows
        } else {
            let step = |link: gpui::Stateful<gpui::Div>| link.mx(px(8.)).pl(px(31.));
            vec![
                step(sidebar_link("shell", Icon::new(Lucide::SquareTerminal), "Abrir shell"))
                    .id(("primeiro-shell", id as u64))
                    .debug_selector(|| format!("primeiro-shell-{id}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_project_shell(id, window, cx)
                    }))
                    .into_any_element(),
                step(sidebar_link("primeiro", Icon::new(IconName::Plus), "Novo terminal"))
                    .id(("primeiro", id as u64))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_new_task(Some(id), window, cx)
                    }))
                    .into_any_element(),
            ]
        };
        let board = self.render_board_row(id, cx);
        let lines = rows.len() + board.is_some() as usize;
        let rows: Vec<_> = board.into_iter().chain(rows).collect();
        // Os botões só aparecem com o mouse em cima, no lugar da contagem.
        let actions = div()
            .absolute()
            .top(px(3.))
            .right(px(4.))
            .flex()
            .rounded(px(7.))
            .bg(hover())
            .opacity(0.)
            .group_hover(group.clone(), |s| s.opacity(1.))
            .when(count == 0, |d| {
                d.child(icon_button(
                    ("fechar-projeto", id as u64),
                    IconName::Close,
                    "Tirar da lista",
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.remove_project(id, cx)
                    }),
                ))
            })
            .children(self.board_switch(id, cx))
            .child(
                icon_button(
                    ("shell-em", id as u64),
                    Lucide::SquareTerminal,
                    "Abrir shell neste projeto",
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_project_shell(id, window, cx)
                    }),
                )
                .debug_selector(|| format!("shell-em-{id}")),
            )
            .child(icon_button(
                ("nova-em", id as u64),
                IconName::Plus,
                "Novo terminal neste projeto",
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_new_task(Some(id), window, cx)
                }),
            ));
        div()
            .mb(px(GAP))
            .child(
                div()
                    .id(("projeto", id as u64))
                    .group(group)
                    .relative()
                    .h(px(ROW))
                    .mx(px(8.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .hover(|s| s.bg(hover()))
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(14.))
                            .text_color(faint())
                            .with_spring(("seta", id as u64), motion::toggle(open), |icon, t| {
                                icon.rotate(gpui::radians(std::f32::consts::FRAC_PI_2 * t))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .child(project.name.clone()),
                    )
                    .child(div().text_size(px(12.)).text_color(faint()).child(count.to_string()))
                    .child(actions)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_project(id, cx))),
            )
            .child(motion::reveal(
                ("conteudo", id as u64),
                rows_height(lines),
                open,
                row_list(rows),
            ))
            .into_any_element()
    }

    /// Em "Ativos" a linha diz de qual projeto é; dentro do projeto, mostra as alterações.
    fn render_task_row(
        &self,
        task: &Task,
        in_active: bool,
        helper: bool,
        awake: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = task.id;
        let indent = if helper { 18. } else { 0. };
        let on = self.active == Some(id) && self.page == Page::Task;
        let status = self.status(id, cx);
        let said = self.status_text(id, cx);
        let (added, removed) = self.totals.get(&id).copied().unwrap_or_default();
        let place = if in_active { "ativa" } else { "tarefa" };
        let group = SharedString::from(format!("{place}-{id}"));
        let project = self.project(task.project_id).map(|p| p.name.clone());
        let fresh = in_active || id > self.last_known_task;
        let editing = self.renaming.as_ref().filter(|r| r.task == id && !in_active);
        if let Some(r) = editing {
            return div()
                .h(px(ROW))
                .mx(px(8.))
                .pl(px(22.))
                .flex()
                .items_center()
                .child(Input::new(&r.input))
                .into_any_element();
        }
        let number = (self.numbering && !in_active)
            .then(|| self.visible_tasks().iter().position(|t| *t == id))
            .flatten()
            .filter(|n| *n < 9);
        // Trabalhando, a linha só tem o tempo e sobra lugar.
        let project_from = if status == Some(Status::Working) { 250. } else { 330. };
        let row = div()
            .id((place, id as u64))
            .group(group.clone())
            .relative()
            .h(px(ROW))
            .mx(px(8.))
            .px(px(10.))
            // Dentro do projeto, o nome alinha com o nome do projeto.
            .when(!in_active, |d| d.pl(px(34. + indent)))
            // O fio que liga o ajudante a quem o abriu.
            .when(helper, |d| {
                let thread = div().absolute().left(px(17.)).top(px(-GAP)).bottom(px(0.));
                d.child(thread.w(px(1.)).bg(line_strong()))
            })
            .rounded(px(7.))
            .flex()
            .items_center()
            .gap(px(10.))
            .cursor_pointer()
            .when(!on, |d| d.hover(|s| s.bg(hover())))
            .child(div().absolute().inset_0().rounded(px(7.)).bg(selected()).with_spring(
                "selecao",
                motion::toggle(on),
                |d, t| d.opacity(t.clamp(0., 1.)),
            ))
            .when(in_active, |d| {
                d.child(
                    div()
                        .id("estado")
                        .flex_none()
                        .tooltip(tip(match &project {
                            Some(name) => format!("{said} · {name}"),
                            None => said.to_string(),
                        }))
                        .child(motion::live_mark(status, awake)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.5))
                    .text_color(if on || status.is_some() { text() } else { muted() })
                    .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(task.title.clone()),
            )
            .children(self.render_row_badges(id, in_active, cx))
            // Na barra estreita o estado e o tempo valem mais que o nome do projeto, que
            // continua na dica do ponto.
            .when(in_active && self.sidebar_width >= project_from, |d| {
                d.children(project.map(|p| {
                    div().max_w(px(90.)).truncate().text_size(px(12.)).text_color(faint()).child(p)
                }))
            })
            .children(self.render_clash_mark(id, place, cx).map(|m| {
                // Com o mouse em cima, quem aparece é o que vem com os botões.
                div()
                    .flex_none()
                    .child(m)
                    .when(!in_active, |d| d.group_hover(group.clone(), |s| s.opacity(0.)))
            }))
            .when(!in_active, |d| {
                d.children(task_icon(&self.shown_harness(task)).map(|icon| {
                    let icon = icon.size(px(13.)).text_color(faint());
                    div().absolute().left(px(12. + indent)).top(px(11.)).child(icon)
                }))
            })
            .when(!in_active, |d| {
                d.child(div().flex_none().group_hover(group.clone(), |s| s.opacity(0.)).map(|d| {
                    match number {
                        Some(n) => d.child(keycap((n + 1).to_string())),
                        None => match self.helper_mark(id, helper, cx) {
                            Some((said, color)) => d.child(
                                div()
                                    .max_w(px(110.))
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(color)
                                    .child(said),
                            ),
                            None => d.child(stat(added, removed)),
                        },
                    }
                }))
            })
            .when(!in_active, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(5.))
                        .right(px(4.))
                        .rounded(px(7.))
                        .bg(if on { selected() } else { hover() })
                        .opacity(0.)
                        .group_hover(group, |s| s.opacity(1.))
                        .flex()
                        .items_center()
                        // Os botões cobrem o sinal de conflito da linha: ele vem junto.
                        .children(
                            self.render_clash_mark(id, "botoes", cx)
                                .map(|m| div().px(px(6.)).child(m)),
                        )
                        .children(self.compare_row_button(id, cx))
                        .when(self.is_pilot(id), |d| {
                            d.child(
                                icon_button(
                                    ("cancelar-ajudantes", id as u64),
                                    Lucide::UserX,
                                    "Não deixar abrir mais ajudantes",
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.stop_pilot(id, cx)
                                    }),
                                )
                                .size(px(24.)),
                            )
                        })
                        .child(
                            icon_button(
                                ("renomear-tarefa", id as u64),
                                Lucide::Pencil,
                                "Renomear (Ctrl Shift R)",
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.start_rename(id, window, cx)
                                }),
                            )
                            .size(px(24.)),
                        )
                        .child(
                            icon_button(
                                ("arquivar-tarefa", id as u64),
                                Lucide::Archive,
                                "Arquivar (Ctrl Shift A)",
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.ask_archive(id, window, cx)
                                }),
                            )
                            .size(px(24.)),
                        )
                        .child(
                            icon_button(
                                ("remover-tarefa", id as u64),
                                Lucide::Trash,
                                "Remover terminal",
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.ask_remove_task(id, window, cx)
                                }),
                            )
                            .size(px(24.)),
                        ),
                )
            })
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                this.select_task(id, window, cx);
                if e.click_count() == 2 && !in_active {
                    this.start_rename(id, window, cx);
                }
            }));
        div()
            .child(row)
            .with_spring(
                SharedString::from(format!("entrada-{place}-{id}")),
                motion::arrive(fresh),
                |d, t| d.opacity(t.clamp(0., 1.)),
            )
            .into_any_element()
    }

    /// O que um ajudante, ou um fluxo andando, está fazendo agora.
    fn helper_mark(&self, id: i64, helper: bool, cx: &gpui::App) -> Option<(String, gpui::Hsla)> {
        let flow = self.run_line(id);
        if self
            .runs
            .get(&id)
            .is_some_and(|l| l.run.progress == crate::flow::engine::Progress::Cancelled)
        {
            return Some(("cancelado".into(), muted()));
        }
        match self.status(id, cx)? {
            Status::NeedsReply if helper || flow.is_some() => {
                Some(("precisa de você".into(), coral()))
            }
            Status::Working if helper || flow.is_some() => {
                Some((flow.unwrap_or("trabalhando".into()), muted()))
            }
            Status::Done | Status::Exited(_) if helper && flow.is_some() => {
                Some(("pronta".into(), green()))
            }
            Status::Exited(code) if code != 0 => Some((format!("falha, código {code}"), coral())),
            _ => None,
        }
    }

    fn render_tabs(&self, task: &Task, cx: &mut Context<Self>) -> AnyElement {
        let id = task.id;
        let set = self.terminals.get(&id);
        let what = if task.harness == harness::TERMINAL { "terminal" } else { "agente" };
        let agent_gone = set.is_some() && self.status(id, cx).is_none();
        let tabs = set
            .into_iter()
            .flat_map(|s| s.tabs.iter().enumerate())
            .map(|(i, tab)| {
                let on = set.is_some_and(|s| s.active == i);
                let name = self.tab_name(task, tab);
                let label: SharedString = match &task.model {
                    Some(model) if tab.agent => format!("{name} · {model}").into(),
                    _ => name,
                };
                let group = SharedString::from(format!("aba-{i}"));
                div()
                    .id(("aba", i))
                    .group(group.clone())
                    .flex_none()
                    .h(px(30.))
                    .pl(px(12.))
                    .pr(px(4.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(13.))
                    .text_color(if on { text() } else { muted() })
                    .relative()
                    .cursor_pointer()
                    .hover(|s| s.text_color(text()))
                    .child(div().absolute().inset_0().rounded(px(7.)).bg(selected()).with_spring(
                        "aba-ativa",
                        motion::toggle(on),
                        |d, t| d.opacity(t.clamp(0., 1.)),
                    ))
                    .children(self.render_command_mark(&tab.view, cx))
                    .children(
                        self.tab_harness(task, tab)
                            .and_then(|id| agent_icon(&id))
                            .map(|i| div().mr(px(3.)).child(i.size(px(13.)))),
                    )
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
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.select_tab(i, window, cx)),
                    )
            })
            .collect::<Vec<_>>();

        still()
            .id("abas")
            .min_w_0()
            .overflow_x_scroll()
            .flex()
            .items_center()
            .gap(px(4.))
            .children(tabs)
            .children(self.quick_ralph_tabs(task.project_id, cx))
            .child(
                chip("novo-ralph", false)
                    .child("Ralph")
                    .debug_selector(|| "novo-ralph".into())
                    .on_click(cx.listener(|this, _, w, cx| this.open_ralph(w, cx))),
            )
            .when(agent_gone, |d| {
                d.child(
                    div()
                        .id("reabrir-agente")
                        .flex_none()
                        .px(px(10.))
                        .text_size(px(13.))
                        .text_color(muted())
                        .hover(|s| s.text_color(text()))
                        .cursor_pointer()
                        .child(format!("Reabrir {what}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.resume_agent(id, window, cx)
                        })),
                )
            })
            .child(icon_button(
                "novo-terminal",
                IconName::Plus,
                "Nova aba (Ctrl Shift T)",
                cx.listener(|this, _, window, cx| this.open_shell(window, cx)),
            ))
            .into_any_element()
    }

    fn render_task(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(split) = self.panels.layout.0 {
            return self.render_panels(split, cx);
        }
        if let Some(id) = self.active.filter(|id| self.runs.contains_key(id)) {
            return self.render_flow_task(id, cx);
        }
        let Some(id) = self.active_task().map(|t| t.id) else { return self.render_welcome(cx) };
        self.render_terminal(id, self.active_tab(), true, cx)
    }

    /// O terminal de uma tarefa, ou a tela de parado, na área toda ou num painel.
    pub fn render_terminal(
        &self,
        id: i64,
        current: Option<&Tab>,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(lost) = self.render_lost_run(id).filter(|_| current.is_none()) {
            return lost;
        }
        let Some(task) = self.task(id) else { return div().into_any_element() };
        let status = self.status(id, cx);
        let on_agent = current.is_some_and(|t| t.agent);

        let plain = task.harness == harness::TERMINAL;
        let what = if plain { "terminal" } else { "agente" };
        let can_resume = !self.harness(&task.harness).resume_args.is_empty();
        // Com um terminal encerrado à frente o teclado ainda é dele; Enter só vale sem aba.
        let parked = current.is_none() && focused;
        let restart = |cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(px(8.))
                .when(can_resume, |d| {
                    d.child(
                        primary(
                            "retomar",
                            "Retomar conversa",
                            cx.listener(move |this, _, window, cx| {
                                this.resume_agent(id, window, cx)
                            }),
                        )
                        .when(parked, |d| d.child(enter_key())),
                    )
                })
                .child(secondary(
                    "do-zero",
                    if plain { "Abrir de novo" } else { "Começar do zero" },
                    cx.listener(move |this, _, window, cx| {
                        let model = this.task(id).and_then(|t| t.model.clone());
                        let start = Start::New { prompt: "", model: model.as_deref() };
                        this.start_agent(id, start, window, cx)
                    }),
                ))
        };

        let command_bar = current.and_then(|tab| self.render_command_bar(tab, cx));
        let body = match current {
            Some(tab) => div()
                .size_full()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().child(tab.view.clone()))
                .children(command_bar)
                .when(on_agent && matches!(status, Some(Status::Exited(_))), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px(px(16.))
                            .py(px(12.))
                            .border_t_1()
                            .border_color(line())
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(13.))
                            .text_color(muted())
                            .child(match status {
                                Some(Status::Exited(c)) if c != 0 => {
                                    format!("O processo do {what} falhou com código {c}.")
                                }
                                _ => format!("O {what} foi encerrado."),
                            })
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
                        .font_weight(FontWeight::MEDIUM)
                        .child(task.title.clone()),
                )
                .child(
                    div()
                        .mb(px(8.))
                        .text_center()
                        .text_size(px(13.5))
                        .text_color(muted())
                        .child(format!("O {what} está parado. Os arquivos continuam na pasta.")),
                )
                .child(restart(cx))
                .into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(body))
            .children(self.render_queue(id, current, cx))
            .into_any_element()
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        // O mesmo projeto que Ctrl Shift T usa sem nada aberto.
        let first = self.projects.first().map(|p| p.name.clone());
        let (title, text) = if first.is_none() {
            (
                "Vários terminais, uma janela",
                "Abra a pasta de um projeto. Cada terminal pode ter uma cópia do código com \
                 branch própria, e você escolhe o que roda nele.",
            )
        } else {
            (
                "Nenhum terminal aberto",
                "Abra seu shell agora, ou um novo terminal para escolher um agente.",
            )
        };
        center()
            .child(logo(64.))
            .child(
                div().mt(px(14.)).text_size(px(22.)).font_weight(FontWeight::MEDIUM).child(title),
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
            .map(|d| match first {
                None => d.child(primary(
                    "abrir-primeiro",
                    "Abrir projeto",
                    cx.listener(|this, _, window, cx| this.open_add_project(window, cx)),
                )),
                Some(project) => d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(8.))
                        .child(
                            primary(
                                "abrir-shell",
                                format!("Abrir shell em {project}"),
                                cx.listener(|this, _, window, cx| this.open_shell(window, cx)),
                            )
                            .debug_selector(|| "abrir-shell".into())
                            .child(enter_key()),
                        )
                        .child(secondary(
                            "criar-primeira",
                            "Novo terminal",
                            cx.listener(|this, _, window, cx| this.open_new_task(None, window, cx)),
                        )),
                ),
            })
            .into_any_element()
    }

    fn render_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let here = self.toast.is_some();
        let toast = self.toast.clone().or_else(|| self.toast_leaving.clone())?;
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
                        .id("aviso")
                        .relative()
                        .when(here, |d| d.occlude())
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dismiss_toast(cx);
                        }))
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
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .child(div().min_w_0().child(toast.text))
                        .children(toast.action.map(|(label, run)| {
                            secondary(
                                "aviso-acao",
                                label,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    // Clicado de novo enquanto sai, não repete a ação.
                                    if this.toast.is_none() {
                                        return;
                                    }
                                    this.dismiss_toast(cx);
                                    run(this, window, cx);
                                    cx.notify();
                                }),
                            )
                            .h(px(26.))
                        }))
                        .with_spring("aviso-chega", motion::toggle(here).from(0.), |d, t| {
                            d.top(px(10. * (1. - t))).opacity(t.clamp(0., 1.))
                        }),
                )
                .into_any_element(),
        )
    }
}

/// A tecla dentro do botão principal, que é claro.
fn enter_key() -> gpui::Div {
    div().px(px(5.)).rounded(px(4.)).bg(on_accent().opacity(0.12)).text_size(px(11.)).child("Enter")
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
        .px(px(20.))
        .overflow_hidden()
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
                .hover(|s| s.bg(accent().opacity(0.35)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        // Dois cliques voltam à largura de fábrica.
                        if e.click_count == 2 {
                            let normal = Prefs::default();
                            match which {
                                Divider::Sidebar => this.sidebar_width = normal.sidebar_width,
                                Divider::Changes => this.changes_width = normal.changes_width,
                            }
                        } else {
                            this.dragging = Some(which);
                        }
                        cx.notify();
                    }),
                ),
        )
}

pub const TOP: f32 = 46.;
/// Alturas fixas: o recolher precisa saber até onde abrir.
pub const ROW: f32 = 34.;
const GAP: f32 = 2.;
const SECTION: f32 = 32.;

fn rows_height(count: usize) -> f32 {
    (ROW + GAP) * count as f32
}

fn row_list(rows: Vec<AnyElement>) -> gpui::Div {
    div().pt(px(GAP)).flex().flex_col().gap(px(GAP)).children(rows)
}

/// O sistema põe os botões da janela só à esquerda? Então eles ficam no canto da
/// janela, sobre a barra lateral, e não no meio dela.
fn controls_on_left(cx: &gpui::App) -> bool {
    cx.button_layout()
        .is_some_and(|l| l.left.iter().any(Option::is_some) && l.right.iter().all(Option::is_none))
}

/// Dentro da barra de título: o que se clica aqui não arrasta nem maximiza a janela.
pub fn still() -> gpui::Div {
    div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn section(label: &'static str) -> gpui::Div {
    div()
        .h(px(SECTION))
        .pl(px(18.))
        .pr(px(10.))
        .flex()
        .items_center()
        .text_size(px(12.))
        .text_color(faint())
        .child(div().flex_1().child(label))
}

fn sidebar_link(id: &'static str, icon: Icon, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(34.))
        .px(px(10.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .gap(px(10.))
        .text_size(px(13.5))
        .text_color(muted())
        .cursor_pointer()
        .hover(|s| s.bg(hover()).text_color(text()))
        .child(icon.size(px(16.)))
        .child(label)
}
