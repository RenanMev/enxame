//! O quadro de tarefas do projeto: a tela, os movimentos e o que os agentes pedem a ele.

use std::collections::HashMap;

use gpui::{
    div, prelude::*, px, AnyElement, Context, FontWeight, Pixels, Point, Render, SharedString,
    Window,
};
use gpui_component::{Icon, IconName};
use gpui_kit_assets::IconName as Lucide;

use super::{modals::Modal, motion, shell::ROW, theme::*, widgets::*, workspace::*};
use crate::{
    control::{rules, CardAsk},
    harness,
    kanban::{self, Board, Card, Column, Role},
    store::{Project, Store, Task},
    term::Status,
};

#[derive(Default)]
pub struct Kanban {
    /// Só os projetos com o quadro ligado.
    pub boards: HashMap<i64, Board>,
    /// O projeto na tela.
    pub project: i64,
    /// O cartão, com o projeto dele, que o terminal sendo criado vai levar.
    pub starting: Option<(i64, i64)>,
}

/// O cartão sendo arrastado.
#[derive(Clone)]
struct Held {
    number: i64,
    title: SharedString,
}

struct Ghost {
    title: SharedString,
    at: Point<Pixels>,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pl(self.at.x).pt(self.at.y).child(
            div()
                .w(px(230.))
                .p(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(line_strong())
                .bg(selected())
                .shadow_lg()
                .text_size(px(13.))
                .text_color(text())
                .font_family(UI_FONT)
                .truncate()
                .child(self.title.clone()),
        )
    }
}

impl Workspace {
    // ---- dados ----

    pub fn load_boards(&mut self, cx: &mut Context<Self>) {
        for id in self.projects.iter().map(|p| p.id).collect::<Vec<_>>() {
            self.reload_board(id, cx);
        }
    }

    pub fn reload_board(&mut self, project: i64, cx: &mut Context<Self>) {
        match self.store.board(project) {
            Ok(Some(board)) => {
                self.kanban.boards.insert(project, board);
            }
            Ok(None) => {
                self.kanban.boards.remove(&project);
            }
            Err(e) => self.say(format!("Não li o quadro: {e:#}"), true, cx),
        }
        cx.notify();
    }

    /// Grava e relê. `false`: não deu, e a pessoa já foi avisada.
    pub fn change_board(
        &mut self,
        project: i64,
        change: impl FnOnce(&Store) -> anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) -> bool {
        let done = change(&self.store);
        self.reload_board(project, cx);
        if let Err(e) = &done {
            self.say(format!("Não gravei no quadro: {e:#}"), true, cx);
        }
        done.is_ok()
    }

    pub fn open_board(&mut self, project: i64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.kanban.boards.contains_key(&project)
            && !self.change_board(project, |s| s.enable_board(project), cx)
        {
            return;
        }
        self.reload_board(project, cx);
        self.kanban.project = project;
        self.page = Page::Kanban;
        self.collapsed.remove(&project);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn shown_board(&self) -> Option<&Board> {
        self.kanban.boards.get(&self.kanban.project)
    }

    /// Arrastar é decisão da pessoa: vale para qualquer coluna e aceita uma sugestão.
    pub fn place_card(
        &mut self,
        number: i64,
        column: i64,
        before: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let Some(board) = self.shown_board() else { return };
        let Some(card) = board.card(number).cloned() else { return };
        if before == Some(card.id) {
            return;
        }
        let todo = board.column_for(Role::Todo) == Some(column);
        // De volta à lista, outro agente pode pegar.
        let task = card.task.filter(|_| !todo);
        self.change_board(
            self.kanban.project,
            |s| {
                s.accept_card(card.id)?;
                s.move_card(card.id, column, before, task)
            },
            cx,
        );
    }

    /// Abre o "Novo terminal" já com a tarefa; nada é enviado sem a pessoa mandar.
    pub fn start_card(&mut self, number: i64, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.kanban.project;
        let Some(board) = self.shown_board() else { return };
        let Some(card) = board.card(number) else { return };
        let (title, prompt, flow) = (card.title.clone(), board.prompt(card), card.flow);
        self.modal = None;
        self.open_new_task(Some(project), window, cx);
        match flow.filter(|id| self.flows.iter().any(|f| f.id == *id)) {
            Some(flow) => self.choose_flow(flow, window, cx),
            None => self.prefer_agent(window, cx),
        }
        let Some(Modal::NewTask(form)) = &mut self.modal else { return };
        form.extra.card = Some((project, number));
        form.name.clone().update(cx, |n, cx| n.set_value(title, window, cx));
        self.insert_prompt(prompt, window, cx);
        if let Some(Modal::NewTask(form)) = &self.modal {
            form.name.clone().update(cx, |n, cx| n.focus(window, cx));
        }
    }

    /// O terminal criado a partir de um cartão fica com ele.
    pub fn link_started(&mut self, task: i64, cx: &mut Context<Self>) {
        let Some((project, number)) = self.kanban.starting.take() else { return };
        if self.task(task).is_none_or(|t| t.project_id != project) {
            return;
        }
        self.reload_board(project, cx);
        let Some(board) = self.kanban.boards.get(&project) else { return };
        let (Some(card), Some(doing)) = (board.card(number), board.column_for(Role::Doing)) else {
            return;
        };
        if let Some(other) = card.task {
            self.say(format!("A tarefa #{number} já está com o terminal {other}."), true, cx);
            return;
        }
        let id = card.id;
        self.change_board(project, |s| s.move_card(id, doing, None, Some(task)), cx);
    }

    // ---- agentes ----

    /// O quadro como este terminal o vê. Um ajudante parte do que quem o abriu já juntou.
    pub fn read_board(&self, caller: &Task) -> Result<Board, String> {
        let board = self.store.board(caller.project_id);
        let mut board = board
            .map_err(|e| format!("Não li o quadro: {e:#}"))?
            .ok_or("O quadro deste projeto está desligado. Só a pessoa o liga.")?;
        board.reader = Some(self.openers.get(&caller.id).copied().unwrap_or(caller.id));
        Ok(board)
    }

    /// O agente nunca dá uma tarefa por feita nem mexe na de outro.
    pub fn answer_card(
        &mut self,
        caller: &Task,
        ask: CardAsk,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let board = self.read_board(caller)?;
        let ends = matches!(ask, CardAsk::Ready { .. } | CardAsk::Drop { .. });
        if ends && caller.harness == harness::FLOW {
            return Err(
                "Esta tarefa está num fluxo: ela vai para revisão quando ele terminar. Avise \
                        só o fim da sua etapa."
                    .into(),
            );
        }
        let author = rules::line(&caller.title);
        let column = |role| board.column_for(role).ok_or("Falta uma coluna no quadro.");
        let (said, done) = match ask {
            CardAsk::Show { number } => {
                let card = board.find(number, caller.id)?;
                let column = board.columns.iter().find(|c| c.id == card.column);
                let place = column.map(|c| format!("Coluna: {}\n", c.name)).unwrap_or_default();
                let run =
                    card.task.and_then(|t| self.run_line(t)).map(|l| format!("\n\nFluxo: {l}"));
                return Ok(place + &board.describe(card) + &run.unwrap_or_default());
            }
            CardAsk::Take { number } => {
                let card = board.may_take(number, caller.id)?;
                let said = format!("Agora é sua.\n\n{}", board.describe(card));
                (said, self.store.move_card(card.id, column(Role::Doing)?, None, Some(caller.id)))
            }
            CardAsk::Note { number, text } => {
                let card = board.find(number, caller.id)?;
                board.may_note(card)?;
                let text = kanban::note(&text)?;
                let said = format!("Anotado na tarefa #{}.", card.number);
                (said, self.store.note_card(card.id, &author, &text))
            }
            CardAsk::Ready { note } => {
                let card = board.find(None, caller.id)?;
                let to = column(Role::Review)?;
                let said = format!(
                    "Tarefa #{} em revisão. Quem dá por feita é a pessoa; só pegue outra se ela já \
                     tiver pedido.",
                    card.number
                );
                (said, self.leave_card(&board, card, to, Some(caller.id), &author, note)?)
            }
            CardAsk::Drop { note } => {
                let card = board.find(None, caller.id)?;
                let to = column(Role::Todo)?;
                let said = format!("Tarefa #{} de volta à lista.", card.number);
                (said, self.leave_card(&board, card, to, None, &author, note)?)
            }
            CardAsk::Suggest { text } => {
                board.may_suggest()?;
                let (title, body) = kanban::split(&text)?;
                let card = Card {
                    column: column(Role::Todo)?,
                    title,
                    body,
                    suggested_by: Some(author),
                    ..Default::default()
                };
                let number = self
                    .store
                    .add_card(caller.project_id, &card)
                    .map_err(|e| format!("Não gravei no quadro: {e:#}"))?;
                (format!("Sugeri a tarefa #{number}. Ela espera a pessoa aceitar."), Ok(()))
            }
        };
        self.reload_board(caller.project_id, cx);
        done.map(|_| said).map_err(|e| format!("Não gravei no quadro: {e:#}"))
    }

    fn leave_card(
        &self,
        board: &Board,
        card: &Card,
        to: i64,
        task: Option<i64>,
        author: &str,
        note: Option<String>,
    ) -> Result<anyhow::Result<()>, String> {
        let note = note.map(|n| kanban::note(&n)).transpose()?;
        if note.is_some() {
            board.may_note(card)?;
        }
        Ok(note
            .map_or(Ok(()), |n| self.store.note_card(card.id, author, &n))
            .and_then(|_| self.store.move_card(card.id, to, None, task)))
    }

    // ---- barra lateral ----

    pub fn render_board_row(&self, project: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let board = self.kanban.boards.get(&project)?;
        let on = self.page == Page::Kanban && self.kanban.project == project;
        let review = board.cards.iter().filter(|c| board.role_of(c) == Some(Role::Review)).count();
        let waiting = board.cards.iter().filter(|c| c.suggested_by.is_some()).count() + review;
        Some(
            div()
                .id(("quadro", project as u64))
                .relative()
                .h(px(ROW))
                .mx(px(8.))
                .pl(px(34.))
                .pr(px(10.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.5))
                .text_color(if on { text() } else { muted() })
                .cursor_pointer()
                .map(|d| if on { d.bg(selected()) } else { d.hover(|s| s.bg(hover())) })
                .child(
                    div()
                        .absolute()
                        .left(px(12.))
                        .top(px(11.))
                        .child(Icon::new(Lucide::Columns3).size(px(13.)).text_color(faint())),
                )
                .child(div().flex_1().child("Quadro"))
                .when(waiting > 0, |d| {
                    d.child(
                        div()
                            .id("quadro-espera")
                            .child(dot(6., coral(), true))
                            .tooltip(tip(format!("{waiting} esperando você no quadro"))),
                    )
                })
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(faint())
                        .child(board.open_count().to_string()),
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open_board(project, window, cx)),
                )
                .into_any_element(),
        )
    }

    /// Nos botões do projeto, enquanto o quadro está desligado.
    pub fn board_switch(&self, project: i64, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        (!self.kanban.boards.contains_key(&project)).then(|| {
            icon_button(
                ("ligar-quadro", project as u64),
                Lucide::Columns3,
                "Ligar o quadro de tarefas",
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_board(project, window, cx)
                }),
            )
        })
    }

    // ---- tela ----

    pub fn board_title(&self, _: &mut Context<Self>) -> AnyElement {
        let name = self.project(self.kanban.project).map(|p| p.name.clone()).unwrap_or_default();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(8.))
            .text_size(px(13.))
            .child(div().font_weight(FontWeight::MEDIUM).child("Quadro"))
            .child(div().text_color(faint()).child(name))
            .into_any_element()
    }

    pub fn render_board(&self, awake: bool, cx: &mut Context<Self>) -> AnyElement {
        let project: Option<&Project> = self.project(self.kanban.project);
        let (Some(board), Some(_)) = (self.shown_board(), project) else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(muted())
                .child("O quadro deste projeto está desligado.")
                .into_any_element();
        };
        let columns: Vec<_> =
            board.columns.iter().map(|c| self.render_board_column(board, c, awake, cx)).collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .px(px(20.))
                    .pt(px(8.))
                    .pb(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(primary(
                        "nova-no-quadro",
                        "Nova tarefa",
                        cx.listener(|this, _, window, cx| this.open_card(None, None, window, cx)),
                    ))
                    .child(secondary(
                        "issue-no-quadro",
                        "De uma issue",
                        cx.listener(|this, _, window, cx| this.open_card_issues(window, cx)),
                    ))
                    .child(div().flex_1())
                    .child(quiet(
                        "configurar-quadro",
                        "Configurar",
                        cx.listener(|this, _, window, cx| this.open_columns(window, cx)),
                    )),
            )
            .child(
                div()
                    .id("colunas")
                    .flex_1()
                    .min_h_0()
                    .overflow_x_scroll()
                    .px(px(20.))
                    .pb(px(16.))
                    .flex()
                    .gap(px(12.))
                    .children(columns),
            )
            .into_any_element()
    }

    fn render_board_column(
        &self,
        board: &Board,
        column: &Column,
        awake: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = column.id;
        let cards: Vec<_> = board.cards.iter().filter(|c| c.column == id).collect();
        let count = cards.len();
        let cards: Vec<_> =
            cards.into_iter().map(|c| self.render_board_card(board, c, awake, cx)).collect();
        div()
            .id(("coluna", id as u64))
            .flex_1()
            .min_w(px(220.))
            .max_w(px(360.))
            .h_full()
            .rounded(px(10.))
            .border_1()
            .border_color(line())
            .flex()
            .flex_col()
            .drag_over::<Held>(|s, _, _, _| s.bg(raised()).border_color(line_strong()))
            .on_drop(cx.listener(move |this, held: &Held, _, cx| {
                this.place_card(held.number, id, None, cx)
            }))
            .child(
                div()
                    .flex_none()
                    .h(px(40.))
                    .pl(px(12.))
                    .pr(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(column.name.clone()),
                    )
                    .child(div().text_size(px(12.)).text_color(faint()).child(count.to_string()))
                    .child(div().flex_1())
                    .child(icon_button(
                        ("nova-na-coluna", id as u64),
                        IconName::Plus,
                        "Nova tarefa aqui",
                        cx.listener(move |this, _, window, cx| {
                            this.open_card(None, Some(id), window, cx)
                        }),
                    )),
            )
            .child(
                div()
                    .id(("cartoes", id as u64))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .pb(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .when(board.cards.is_empty() && column.role == Some(Role::Todo), |d| {
                        d.child(
                            div()
                                .p(px(4.))
                                .text_size(px(13.))
                                .line_height(px(19.))
                                .text_color(muted())
                                .child(
                                    "Crie uma tarefa e abra um agente nela. Os agentes deste \
                                     projeto também leem o quadro com “enxame quadro”.",
                                ),
                        )
                    })
                    .children(cards),
            )
            .into_any_element()
    }

    fn render_board_card(
        &self,
        board: &Board,
        card: &Card,
        awake: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id, number, column) = (card.id, card.number, card.column);
        let group = SharedString::from(format!("cartao-{id}"));
        let done = board.is_done(card);
        let waits = board.waits_for(card);
        let held = Held { number, title: format!("#{number} {}", card.title).into() };
        let small = |s: String| div().text_size(px(12.)).text_color(faint()).child(s);
        let owner = card.task.and_then(|t| self.any_task(t)).map(|t| {
            let status = self.status(t.id, cx);
            let live = matches!(status, Some(Status::Working | Status::NeedsReply));
            let task = t.id;
            div()
                .id(("terminal-do-cartao", id as u64))
                .min_w_0()
                .h(px(22.))
                .px(px(6.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(muted())
                .hover(|s| s.bg(selected()).text_color(text()))
                .tooltip(tip(format!("Ir para o terminal: {}", self.status_text(t.id, cx))))
                .map(|d| match live {
                    true => d.child(motion::live_mark(status, awake)),
                    false => d.children(
                        task_icon(&self.shown_harness(t)).map(|i| i.size(px(12.)).flex_none()),
                    ),
                })
                .child(div().min_w_0().truncate().child(t.title.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if this.task(task).is_some() {
                        this.select_task(task, window, cx)
                    } else {
                        this.say("Esse terminal está arquivado.", false, cx)
                    }
                }))
        });
        let foot = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(small(format!("#{number}")))
            .children(owner)
            // Quem já está nela resolveu o que esperava.
            .when(!waits.is_empty() && !done && card.task.is_none(), |d| {
                d.child(small(format!("espera {}", kanban::numbers(&waits))))
            })
            .child(div().flex_1())
            .when(!card.notes.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(12.))
                        .text_color(faint())
                        .child(Icon::new(Lucide::MessageSquare).size(px(12.)))
                        .child(card.notes.len().to_string()),
                )
            });
        div()
            .id(("cartao", id as u64))
            .group(group.clone())
            .relative()
            .flex_none()
            .p(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(line_strong())
            .bg(raised())
            .flex()
            .flex_col()
            .gap(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(hover()))
            .on_drag(held, |held, at, _, cx| cx.new(|_| Ghost { title: held.title.clone(), at }))
            // Soltar sobre um cartão põe antes dele.
            .drag_over::<Held>(|s, _, _, _| s.border_color(accent()))
            .on_drop(cx.listener(move |this, held: &Held, _, cx| {
                cx.stop_propagation();
                this.place_card(held.number, column, Some(id), cx)
            }))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .line_clamp(3)
                    .text_color(if done { muted() } else { text() })
                    .child(card.title.clone()),
            )
            .children(card.suggested_by.as_ref().map(|who| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(coral())
                            .child(format!("Sugerida por “{who}”")),
                    )
                    .child(icon_button(
                        ("aceitar", id as u64),
                        IconName::Check,
                        "Aceitar a sugestão",
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.change_board(this.kanban.project, |s| s.accept_card(id), cx);
                        }),
                    ))
                    .child(icon_button(
                        ("recusar", id as u64),
                        IconName::Close,
                        "Recusar e apagar",
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.change_board(this.kanban.project, |s| s.remove_card(id), cx);
                        }),
                    ))
            }))
            .child(foot)
            .when(self.can_start(board, card), |d| {
                d.child(
                    div()
                        .absolute()
                        .right(px(6.))
                        .bottom(px(5.))
                        .rounded(px(7.))
                        .bg(hover())
                        .opacity(0.)
                        .group_hover(group, |s| s.opacity(1.))
                        .child(icon_button(
                            ("comecar", id as u64),
                            Lucide::Play,
                            "Abrir um agente nesta tarefa",
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.start_card(number, window, cx)
                            }),
                        )),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_card(Some(number), None, window, cx)
            }))
            .into_any_element()
    }

    pub fn can_start(&self, board: &Board, card: &Card) -> bool {
        card.task.is_none()
            && card.suggested_by.is_none()
            && !matches!(board.role_of(card), Some(Role::Review | Role::Done))
            && board.waits_for(card).is_empty()
    }

    /// O terminal puro não recebe pedido: troca pelo último agente usado.
    pub fn prefer_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::NewTask(form)) = &self.modal else { return };
        if form.flow.is_some() || form.harness != harness::TERMINAL {
            return;
        }
        let last = self.tasks.iter().rev().map(|t| t.harness.clone());
        let agent = last
            .chain(self.harnesses.iter().map(|h| h.id.clone()))
            .find(|id| self.harnesses.iter().any(|h| h.id == *id) && self.is_installed(id));
        if let Some(agent) = agent {
            self.choose_harness(agent, window, cx);
        }
    }
}
