//! As janelas do quadro: a tarefa, as issues e as colunas.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, SharedString, Subscription,
    Window,
};
use gpui_component::{
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    IconName,
};
use gpui_kit_assets::IconName as Lucide;

use super::{
    attention::elapsed, issues::IssuePicker, modals::Modal, theme::*, widgets::*, workspace::*,
};
use crate::{
    issues::Issue,
    kanban::{self, Card, Column, Role},
};

pub struct CardForm {
    /// `None`: uma tarefa nova.
    number: Option<i64>,
    column: i64,
    /// A coluna ao abrir: um agente pode mover a tarefa com a janela aberta.
    from: i64,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    criteria: Entity<TextareaState>,
    needs: Entity<InputState>,
    flow: Option<i64>,
    /// Apagar pede um segundo clique.
    deleting: bool,
    error: Option<SharedString>,
    _sub: Subscription,
}

pub struct ColumnsForm {
    rows: Vec<(Column, Entity<InputState>)>,
    error: Option<SharedString>,
}

impl Workspace {
    // ---- tarefa ----

    pub fn open_card(
        &mut self,
        number: Option<i64>,
        column: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(board) = self.shown_board() else { return };
        let card = match number {
            Some(n) => match board.card(n) {
                Some(card) => card.clone(),
                None => return,
            },
            None => Card::default(),
        };
        let Some(column) =
            number.map(|_| card.column).or(column).or_else(|| board.column_for(Role::Todo))
        else {
            return;
        };
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(card.title)
                .placeholder("O que precisa ser feito")
        });
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(card.body)
                .placeholder("Contexto, arquivos, o que já se sabe")
        });
        let criteria = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(card.criteria)
                .placeholder("Um por linha. Ex.: os testes passam")
        });
        let needs = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(kanban::numbers(&card.needs))
                .placeholder("Ex.: #3, #5")
        });
        let sub = cx.subscribe_in(&title, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit(window, cx);
            }
        });
        let form = CardForm {
            number,
            column,
            from: column,
            title: title.clone(),
            body,
            criteria,
            needs,
            flow: card.flow,
            deleting: false,
            error: None,
            _sub: sub,
        };
        self.open_modal(Modal::Card(form), window, cx);
        title.update(cx, |t, cx| t.focus(window, cx));
    }

    /// Grava o que está na janela e devolve o número. O erro fica na própria janela.
    fn save_card_form(&mut self, cx: &mut Context<Self>) -> Option<i64> {
        let project = self.kanban.project;
        let Some(Modal::Card(form)) = &self.modal else { return None };
        let (number, column, flow) = (form.number, form.column, form.flow);
        let moved = form.from != column;
        let title = kanban::title(&form.title.read(cx).value());
        let body = form.body.read(cx).value().trim().to_string();
        let criteria = form.criteria.read(cx).value().trim().to_string();
        let needs = form.needs.read(cx).value().to_string();
        let board = self.kanban.boards.get(&project)?;
        let read = if title.is_empty() {
            Err("Escreva o título da tarefa.".to_string())
        } else if [&body, &criteria].iter().any(|t| t.chars().count() > kanban::MAX_BODY) {
            Err(format!("O texto passa de {} caracteres.", kanban::MAX_BODY))
        } else {
            board.read_needs(&needs, number)
        };
        let needs = match read {
            Ok(needs) => needs,
            Err(e) => {
                self.card_error(e, cx);
                return None;
            }
        };
        let old = number.and_then(|n| board.card(n)).cloned();
        let new =
            Card { title, body, criteria, needs, column, flow, ..old.clone().unwrap_or_default() };
        let saved = match &old {
            Some(old) => self.store.save_card(project, &new).map(|_| old.number),
            None if number.is_some() => Err(anyhow::anyhow!("a tarefa foi apagada")),
            None => self.store.add_card(project, &new),
        };
        self.reload_board(project, cx);
        match saved {
            Ok(n) => {
                if old.is_some() && moved {
                    self.place_card(n, column, None, cx);
                }
                Some(n)
            }
            Err(e) => {
                self.card_error(format!("Não gravei: {e:#}"), cx);
                None
            }
        }
    }

    fn card_error(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(Modal::Card(form)) = &mut self.modal {
            form.error = Some(text.into());
        }
        cx.notify();
    }

    pub fn submit_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.save_card_form(cx).is_some() {
            self.close_modal(window, cx);
        }
    }

    fn delete_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Card(form)) = &mut self.modal else { return };
        if !std::mem::replace(&mut form.deleting, true) {
            cx.notify();
            return;
        }
        let card = form.number.and_then(|n| Some(self.shown_board()?.card(n)?.id));
        if let Some(id) = card {
            self.change_board(self.kanban.project, |s| s.remove_card(id), cx);
        }
        self.close_modal(window, cx);
    }

    pub fn render_card_form(&self, form: &CardForm, cx: &mut Context<Self>) -> AnyElement {
        let Some(board) = self.shown_board() else { return div().into_any_element() };
        let card = form.number.and_then(|n| board.card(n));
        let columns = board.columns.iter().map(|c| {
            let id = c.id;
            chip(("mover-para", id as u64), id == form.column).child(c.name.clone()).on_click(
                cx.listener(move |this, _, _, cx| {
                    if let Some(Modal::Card(form)) = &mut this.modal {
                        form.column = id;
                        cx.notify();
                    }
                }),
            )
        });
        let columns: Vec<_> = columns.collect();
        let flows = self.flows.iter().filter(|f| f.flow.agents || form.flow == Some(f.id));
        let flows = flows.map(|f| (Some(f.id), f.flow.name.clone()));
        let flows: Vec<_> = std::iter::once((None, "O agente escolhe".to_string()))
            .chain(flows)
            .map(|(id, name)| {
                chip(("com-fluxo", id.unwrap_or(0) as u64), id == form.flow).child(name).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(Modal::Card(form)) = &mut this.modal {
                            form.flow = id;
                            cx.notify();
                        }
                    }),
                )
            })
            .collect();
        let block = |label: &'static str, field: AnyElement| {
            div().flex().flex_col().gap(px(6.)).child(field_label(label)).child(field)
        };
        // Ao lado, e não em cima: a janela tem de caber numa tela baixa.
        let beside = |label: &'static str, chips: Vec<_>| {
            div()
                .flex()
                .gap(px(10.))
                .child(field_label(label).flex_none().w(px(48.)).pt(px(6.)))
                .child(div().flex_1().min_w_0().flex().flex_wrap().gap(px(4.)).children(chips))
        };
        let owner = card.and_then(|c| c.task).and_then(|t| self.any_task(t));
        let notes = card.map(|c| c.notes.as_slice()).unwrap_or_default();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let notes: Vec<_> = notes
            .iter()
            .map(|n| {
                let ago = elapsed(Duration::from_secs(now.saturating_sub(n.at.max(0) as u64)));
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(faint())
                            .child(format!("{} · {ago}", n.author)),
                    )
                    .child(div().text_size(px(13.)).line_height(px(19.)).child(n.body.clone()))
            })
            .collect();
        let start = form.number.filter(|_| card.is_some_and(|c| self.can_start(board, c)));
        div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(
                match form.number {
                    Some(n) => format!("Tarefa #{n}"),
                    None => "Nova tarefa".into(),
                },
            ))
            .child(block("Título", Input::new(&form.title).into_any_element()))
            .child(block("Descrição", Textarea::new(&form.body).h(px(60.)).into_any_element()))
            .child(block(
                "Está pronta quando",
                Textarea::new(&form.criteria).h(px(56.)).into_any_element(),
            ))
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .child(
                        block("Depende de", Input::new(&form.needs).into_any_element())
                            .flex_1()
                            .min_w_0(),
                    )
                    .children(owner.map(|t| {
                        let title = div().pt(px(4.)).truncate().text_size(px(13.));
                        block("Terminal", title.child(t.title.clone()).into_any_element())
                            .flex_1()
                            .min_w_0()
                    })),
            )
            .child(beside("Fluxo", flows))
            .child(beside("Coluna", columns))
            .when(!notes.is_empty(), |d| {
                d.child(block(
                    "Anotações",
                    div()
                        .id("anotacoes")
                        .max_h(px(84.))
                        .overflow_y_scroll()
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(base())
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .children(notes)
                        .into_any_element(),
                ))
            })
            .children(form.error.clone().map(|e| {
                div().text_size(px(13.)).line_height(px(19.)).text_color(coral()).child(e)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(form.number.is_some(), |d| {
                        d.child(match form.deleting {
                            true => danger(
                                "apagar-tarefa",
                                "Apagar mesmo",
                                cx.listener(|t, _, w, cx| t.delete_card(w, cx)),
                            ),
                            false => quiet(
                                "apagar-tarefa",
                                "Apagar",
                                cx.listener(|t, _, w, cx| t.delete_card(w, cx)),
                            ),
                        })
                    })
                    .child(div().flex_1())
                    .child(quiet(
                        "cancelar",
                        "Cancelar",
                        cx.listener(|t, _, w, cx| t.close_modal(w, cx)),
                    ))
                    .when(start.is_some(), |d| {
                        d.child(secondary(
                            "comecar-tarefa",
                            "Salvar e abrir agente",
                            cx.listener(|t, _, w, cx| {
                                if let Some(n) = t.save_card_form(cx) {
                                    t.start_card(n, w, cx);
                                }
                            }),
                        ))
                    })
                    .child(primary(
                        "salvar-tarefa",
                        if form.number.is_some() { "Salvar" } else { "Criar tarefa" },
                        cx.listener(|t, _, w, cx| t.submit(w, cx)),
                    )),
            )
            .into_any_element()
    }

    // ---- issues ----

    pub fn open_card_issues(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = IssuePicker::new(window, cx);
        self.open_modal(Modal::CardIssues(picker), window, cx);
        self.focus_issues(window, cx);
        self.load_issues(cx);
    }

    pub fn card_from_issue(&mut self, issue: Issue, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.kanban.project;
        let Some(column) = self.shown_board().and_then(|b| b.column_for(Role::Todo)) else {
            return;
        };
        let name = issue.name();
        let start = format!("#{} ", issue.number);
        let repeated =
            self.shown_board().and_then(|b| b.cards.iter().find(|c| c.title.starts_with(&start)));
        if let Some(card) = repeated {
            self.say(format!("Essa issue já é a tarefa #{}.", card.number), false, cx);
            return;
        }
        let card = Card {
            column,
            title: kanban::title(&name),
            body: issue.prompt(),
            ..Default::default()
        };
        if self.change_board(project, |s| s.add_card(project, &card).map(|_| ()), cx) {
            self.close_modal(window, cx);
        }
    }

    // ---- colunas ----

    pub fn open_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(board) = self.shown_board() else { return };
        let columns = board.columns.clone();
        let rows = columns.into_iter().map(|c| self.column_row(c, window, cx)).collect();
        self.open_modal(Modal::Columns(ColumnsForm { rows, error: None }), window, cx);
    }

    fn column_row(
        &self,
        column: Column,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Column, Entity<InputState>) {
        let name = column.name.clone();
        let input = cx.new(|cx| {
            InputState::new(window, cx).default_value(name).placeholder("Nome da coluna")
        });
        (column, input)
    }

    fn columns_form(&mut self) -> Option<&mut ColumnsForm> {
        match &mut self.modal {
            Some(Modal::Columns(form)) => Some(form),
            _ => None,
        }
    }

    fn shift_column(&mut self, at: usize, by: isize, cx: &mut Context<Self>) {
        if let Some(form) = self.columns_form() {
            if let Some(to) = at.checked_add_signed(by).filter(|to| *to < form.rows.len()) {
                form.rows.swap(at, to);
            }
        }
        cx.notify();
    }

    pub fn submit_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.kanban.project;
        let Some(Modal::Columns(form)) = &self.modal else { return };
        let columns: Vec<Column> = form
            .rows
            .iter()
            .map(|(c, input)| Column { name: kanban::title(&input.read(cx).value()), ..c.clone() })
            .collect();
        let saved = if columns.iter().any(|c| c.name.is_empty()) {
            Err("Toda coluna precisa de um nome.".to_string())
        } else {
            let saved = self.store.save_columns(project, &columns);
            saved.map_err(|e| format!("Não gravei: {e:#}. Mova as tarefas antes."))
        };
        match saved {
            Ok(()) => {
                self.reload_board(project, cx);
                self.close_modal(window, cx);
            }
            Err(e) => {
                if let Some(form) = self.columns_form() {
                    form.error = Some(e.into());
                }
                cx.notify();
            }
        }
    }

    fn turn_board_off(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.kanban.project;
        if !self.change_board(project, |s| s.disable_board(project), cx) {
            return;
        }
        self.page = Page::Task;
        self.close_modal(window, cx);
        self.say("Quadro desligado. As tarefas voltam se você o ligar de novo.", false, cx);
    }

    pub fn render_columns(&self, form: &ColumnsForm, cx: &mut Context<Self>) -> AnyElement {
        let last = form.rows.len().saturating_sub(1);
        let rows: Vec<_> = form
            .rows
            .iter()
            .enumerate()
            .map(|(i, (column, input))| {
                let purpose = column.role.map_or("só organiza", Role::purpose);
                let up = cx.listener(move |t, _, _, cx| t.shift_column(i, -1, cx));
                let down = cx.listener(move |t, _, _, cx| t.shift_column(i, 1, cx));
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().w(px(150.)).flex_none().child(Input::new(input)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(faint())
                            .child(purpose),
                    )
                    .child(
                        icon_button(("subir", i), IconName::ArrowUp, "Mais à esquerda", up)
                            .when(i == 0, |d| d.opacity(0.3)),
                    )
                    .child(
                        icon_button(("descer", i), Lucide::ArrowDown, "Mais à direita", down)
                            .when(i == last, |d| d.opacity(0.3)),
                    )
                    .child(match column.role {
                        // Os agentes dependem delas; dá para renomear, não para tirar.
                        Some(_) => div().size(px(28.)).into_any_element(),
                        None => icon_button(
                            ("tirar-coluna", i),
                            Lucide::Trash,
                            "Tirar coluna",
                            cx.listener(move |this, _, _, cx| {
                                if let Some(form) = this.columns_form() {
                                    form.rows.remove(i);
                                }
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                    })
            })
            .collect();
        div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child("Colunas do quadro"),
            )
            .children(rows)
            .child(div().flex().child(secondary(
                "nova-coluna",
                "Nova coluna",
                cx.listener(|this, _, window, cx| {
                    let column = Column { id: 0, name: String::new(), role: None };
                    let row = this.column_row(column, window, cx);
                    row.1.update(cx, |i, cx| i.focus(window, cx));
                    if let Some(form) = this.columns_form() {
                        form.rows.push(row);
                    }
                    cx.notify();
                }),
            )))
            .children(form.error.clone().map(|e| {
                div().text_size(px(13.)).line_height(px(19.)).text_color(coral()).child(e)
            }))
            .child(
                div()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(quiet(
                        "desligar-quadro",
                        "Desligar quadro",
                        cx.listener(|t, _, w, cx| t.turn_board_off(w, cx)),
                    ))
                    .child(div().flex_1())
                    .child(quiet(
                        "cancelar",
                        "Cancelar",
                        cx.listener(|t, _, w, cx| t.close_modal(w, cx)),
                    ))
                    .child(primary(
                        "salvar-colunas",
                        "Salvar",
                        cx.listener(|t, _, w, cx| t.submit(w, cx)),
                    )),
            )
            .into_any_element()
    }
}
