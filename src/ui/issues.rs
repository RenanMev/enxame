//! Escolher uma issue do GitHub para começar um terminal.

use gpui::{
    actions, div, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, KeyBinding,
    ScrollHandle, SharedString, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};

use super::{modals::Modal, theme::*, widgets::*, workspace::*};
use crate::issues::{self, Issue};

actions!(enxame, [FromIssue]);

pub fn bind_keys(cx: &mut App) {
    // Sem contexto: em compilações de depuração a biblioteca usa a mesma tecla para o
    // inspetor, e só outra sem contexto, registrada depois, passa na frente.
    cx.bind_keys([KeyBinding::new("ctrl-shift-i", FromIssue, None)]);
}

pub struct IssuePicker {
    query: Entity<InputState>,
    pub index: usize,
    scroll: ScrollHandle,
    /// `None` enquanto o `gh` não respondeu.
    found: Option<Result<Vec<Issue>, SharedString>>,
    /// Descarta a resposta de um pedido que já foi trocado.
    request: u64,
    _sub: Subscription,
}

impl IssuePicker {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Buscar issue"));
        let sub =
            cx.subscribe_in(
                &query,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        if let Some(p) = this.issue_picker() {
                            p.index = 0;
                            p.scroll.scroll_to_item(0);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.pick_issue(None, window, cx),
                    _ => {}
                },
            );
        Self { query, index: 0, scroll: ScrollHandle::new(), found: None, request: 0, _sub: sub }
    }

    fn shown(&self, cx: &App) -> Vec<&Issue> {
        let query = self.query.read(cx).value().to_string();
        match &self.found {
            Some(Ok(all)) => all.iter().filter(|i| i.matches(&query)).collect(),
            _ => vec![],
        }
    }

    /// Setas: dá a volta e mantém a linha à vista.
    pub fn step(&mut self, step: isize, cx: &App) {
        let n = self.shown(cx).len() as isize;
        if n > 0 {
            self.index = (self.index as isize + step).rem_euclid(n) as usize;
            self.scroll.scroll_to_item(self.index);
        }
    }
}

impl Workspace {
    /// Abre a lista dentro do "Novo terminal", abrindo-o antes se preciso.
    pub fn open_issues(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.modal {
            None => self.open_new_task(None, window, cx),
            Some(Modal::NewTask(_)) => {}
            _ => return,
        }
        if !matches!(&self.modal, Some(Modal::NewTask(f)) if f.extra.issues.is_none()) {
            return;
        }
        let picker = IssuePicker::new(window, cx);
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            form.extra.list = None;
            form.extra.issues = Some(picker);
        }
        self.focus_issues(window, cx);
        self.load_issues(cx);
    }

    pub fn focus_issues(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.issue_picker() {
            p.query.clone().update(cx, |q, cx| q.focus(window, cx));
        }
    }

    pub fn issue_picker(&mut self) -> Option<&mut IssuePicker> {
        match &mut self.modal {
            Some(Modal::CardIssues(picker)) => Some(picker),
            Some(Modal::NewTask(form)) => form.extra.issues.as_mut(),
            _ => None,
        }
    }

    pub fn load_issues(&mut self, cx: &mut Context<Self>) {
        let project = match &self.modal {
            Some(Modal::NewTask(form)) => form.project,
            Some(Modal::CardIssues(_)) => self.kanban.project,
            _ => return,
        };
        let Some(dir) = self.project(project).map(|p| p.path.clone()) else { return };
        let Some(picker) = self.issue_picker() else { return };
        // Número global: fechar e reabrir a lista não pode repetir o anterior.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        picker.request = request;
        picker.found = None;
        picker.index = 0;
        cx.notify();
        let work = cx.background_spawn(async move { issues::list(&dir) });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            this.update(cx, |this, cx| {
                if let Some(p) = this.issue_picker().filter(|p| p.request == request) {
                    p.found = Some(found.map_err(Into::into));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Preenche nome, branch e pedido; nada é enviado sem a pessoa mandar.
    pub fn pick_issue(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picker = match &self.modal {
            Some(Modal::NewTask(form)) => form.extra.issues.as_ref(),
            Some(Modal::CardIssues(picker)) => Some(picker),
            _ => None,
        };
        let Some(picker) = picker else { return };
        let Some(issue) = picker.shown(cx).get(index.unwrap_or(picker.index)).map(|i| (*i).clone())
        else {
            return;
        };
        if matches!(self.modal, Some(Modal::CardIssues(_))) {
            self.card_from_issue(issue, window, cx);
            return;
        }
        self.prefer_agent(window, cx);
        let branch = cx.new(|cx| InputState::new(window, cx).placeholder("nome-da-branch"));
        branch.update(cx, |b, cx| b.set_value(issue.branch(), window, cx));
        let Some(Modal::NewTask(form)) = &mut self.modal else { return };
        form.extra.issues = None;
        form.extra.branch = Some(branch);
        form.error = None;
        let name = form.name.clone();
        name.update(cx, |n, cx| {
            if n.value().trim().is_empty() {
                n.set_value(issue.name(), window, cx);
            }
        });
        self.insert_prompt(issue.prompt(), window, cx);
        name.update(cx, |n, cx| n.focus(window, cx));
    }

    pub fn render_issues(
        &self,
        project: i64,
        // No quadro o projeto já está escolhido.
        choose: bool,
        picker: &IssuePicker,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let projects = self
            .projects
            .iter()
            .map(|p| {
                let id = p.id;
                chip(("issues-de", id as u64), id == project).child(p.name.clone()).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.choose_project(id, window, cx);
                        this.load_issues(cx);
                    }),
                )
            })
            .collect::<Vec<_>>();
        let message = |text: SharedString, color| {
            div()
                .px(px(10.))
                .py(px(12.))
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        let retry = |cx: &mut Context<Self>| {
            div().px(px(10.)).pb(px(8.)).flex().child(secondary(
                "tentar-issues",
                "Tentar de novo",
                cx.listener(|this, _, window, cx| {
                    // Este botão some enquanto carrega; o teclado volta à busca.
                    if let Some(p) = this.issue_picker() {
                        p.query.clone().update(cx, |q, cx| q.focus(window, cx));
                    }
                    this.load_issues(cx)
                }),
            ))
        };
        let shown = picker.shown(cx);
        let body: Vec<AnyElement> = match &picker.found {
            None => vec![message("Buscando as issues abertas…".into(), muted())],
            Some(Err(e)) => {
                vec![message(e.clone(), coral()), retry(cx).into_any_element()]
            }
            Some(Ok(all)) if all.is_empty() => vec![
                message("Este projeto não tem issues abertas.".into(), muted()),
                retry(cx).into_any_element(),
            ],
            Some(Ok(_)) if shown.is_empty() => {
                vec![message("Nenhuma issue com esse texto.".into(), muted())]
            }
            Some(Ok(_)) => shown
                .iter()
                .enumerate()
                .map(|(i, issue)| {
                    let on = i == picker.index;
                    let labels = issue
                        .labels
                        .iter()
                        .take(2)
                        .map(|l| l.name.clone())
                        .collect::<Vec<_>>()
                        .join(", ");
                    div()
                        .id(("issue", i))
                        .flex_none()
                        .h(px(34.))
                        .px(px(10.))
                        .rounded(px(7.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(13.))
                        .cursor_pointer()
                        .when(on, |d| d.bg(selected()))
                        .when(!on, |d| d.hover(|s| s.bg(hover())))
                        .child(
                            div()
                                .flex_none()
                                .w(px(40.))
                                .font_family(MONO)
                                .text_size(px(12.))
                                .text_color(faint())
                                .child(format!("#{}", issue.number)),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(issue.title.clone()))
                        .child(
                            div()
                                .flex_none()
                                .max_w(px(120.))
                                .truncate()
                                .text_size(px(12.))
                                .text_color(faint())
                                .child(labels),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_issue(Some(i), window, cx)
                        }))
                        .into_any_element()
                })
                .collect(),
        };
        div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(if choose {
                "Começar de uma issue"
            } else {
                "Tarefa de uma issue"
            }))
            .when(choose && self.projects.len() > 1, |d| {
                d.child(div().flex().flex_wrap().gap(px(4.)).children(projects))
            })
            .child(Input::new(&picker.query))
            .child(
                div()
                    .id("lista-issues")
                    .max_h(px(250.))
                    .min_h(px(90.))
                    .overflow_y_scroll()
                    .track_scroll(&picker.scroll)
                    .flex()
                    .flex_col()
                    .children(body),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().text_size(px(12.)).text_color(faint()).child(if choose {
                        "Setas escolhem, Enter preenche o formulário. Nada é enviado ainda."
                    } else {
                        "Setas escolhem, Enter cria a tarefa no quadro."
                    }))
                    .child(quiet(
                        "voltar-das-issues",
                        "Voltar",
                        cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                    )),
            )
            .into_any_element()
    }
}
