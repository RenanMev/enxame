//! Pedidos salvos: inserir no "Novo terminal" ou enviar a um agente aberto.

use gpui::{
    actions, div, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, KeyBinding,
    ScrollHandle, SharedString, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};

use super::{
    modals::{Modal, NewTaskForm},
    theme::*,
    widgets::*,
    workspace::*,
};
use crate::{
    harness,
    store::SavedPrompt,
    term::{Delivery, Status, TerminalView},
};

actions!(enxame, [SavedPrompts]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("ctrl-shift-s", SavedPrompts, Some("Workspace"))]);
}

pub struct PromptList {
    query: Entity<InputState>,
    index: usize,
    scroll: ScrollHandle,
    /// O agente que recebe; sem ele, o pedido vai para o campo do formulário.
    to: Option<Entity<TerminalView>>,
    editing: Option<Editing>,
    deleting: bool,
    _sub: Subscription,
}

struct Editing {
    id: Option<i64>,
    name: Entity<InputState>,
    body: Entity<TextareaState>,
    error: Option<&'static str>,
    _sub: Subscription,
}

/// O nome sendo dado ao pedido que está no formulário.
pub struct Naming {
    input: Entity<InputState>,
    _sub: Subscription,
}

fn matches(p: &SavedPrompt, query: &str) -> bool {
    crate::text::matches(query, &format!("{} {}", p.name, p.body))
}

impl Workspace {
    pub fn load_prompts(&mut self, cx: &mut Context<Self>) {
        match self.store.prompts() {
            Ok(all) => self.start.prompts = all,
            Err(e) => self.say(format!("Não li os pedidos salvos: {e:#}"), true, cx),
        }
    }

    fn prompt_list(&mut self) -> Option<&mut PromptList> {
        match &mut self.modal {
            Some(Modal::Prompts(list)) => Some(list),
            Some(Modal::NewTask(form)) => form.extra.list.as_mut(),
            _ => None,
        }
    }

    fn list_ref(&self) -> Option<&PromptList> {
        match &self.modal {
            Some(Modal::Prompts(list)) => Some(list),
            Some(Modal::NewTask(form)) => form.extra.list.as_ref(),
            _ => None,
        }
    }

    fn shown_prompts(&self, list: &PromptList, cx: &App) -> Vec<SavedPrompt> {
        let query = list.query.read(cx).value().to_string();
        self.start.prompts.iter().filter(|p| matches(p, &query)).cloned().collect()
    }

    fn highlighted(&self, cx: &App) -> Option<SavedPrompt> {
        let list = self.list_ref()?;
        self.shown_prompts(list, cx).into_iter().nth(list.index)
    }

    /// Setas nas listas de dentro (issues e pedidos).
    pub fn move_list(&mut self, step: isize, cx: &mut Context<Self>) -> bool {
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            if let Some(picker) = &mut form.extra.issues {
                picker.step(step, cx);
                cx.notify();
                return true;
            }
        }
        let Some(list) = self.list_ref() else { return false };
        // Editando, as setas são do texto.
        if list.editing.is_some() {
            return false;
        }
        let n = self.shown_prompts(list, cx).len() as isize;
        if let Some(list) = self.prompt_list().filter(|_| n > 0) {
            list.index = (list.index as isize + step).rem_euclid(n) as usize;
            list.scroll.scroll_to_item(list.index);
            list.deleting = false;
        }
        cx.notify();
        true
    }

    /// Escape volta um passo antes de fechar a janela. `true`: já tratou.
    pub fn back_out(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(self.modal, Some(Modal::RemoveTask { .. })) {
            self.cancel_removals();
        }
        if let Some(list) = self.prompt_list() {
            if list.editing.take().is_some() {
                list.query.clone().update(cx, |q, cx| q.focus(window, cx));
                cx.notify();
                return true;
            }
        }
        let Some(Modal::NewTask(form)) = &mut self.modal else { return false };
        let inner = form.extra.issues.take().is_some()
            || form.extra.list.take().is_some()
            || form.extra.naming.take().is_some();
        if inner {
            form.prompt.update(cx, |p, cx| p.focus(window, cx));
            cx.notify();
        }
        inner
    }

    fn new_list(
        &mut self,
        to: Option<Entity<TerminalView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PromptList {
        self.load_prompts(cx);
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Buscar pedido salvo"));
        let sub =
            cx.subscribe_in(
                &query,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        if let Some(list) = this.prompt_list() {
                            list.index = 0;
                            list.scroll.scroll_to_item(0);
                            list.deleting = false;
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.use_prompt(None, window, cx),
                    _ => {}
                },
            );
        PromptList {
            query,
            index: 0,
            scroll: ScrollHandle::new(),
            to,
            editing: None,
            deleting: false,
            _sub: sub,
        }
    }

    /// Ctrl Shift S: num "Novo terminal", escolhe para o campo; senão, para o agente à frente.
    pub fn toggle_prompts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.modal {
            Some(Modal::Prompts(_)) => return self.close_modal(window, cx),
            Some(Modal::NewTask(form)) => {
                if form.extra.list.is_some() || form.extra.issues.is_some() {
                    return;
                }
                let list = self.new_list(None, window, cx);
                let query = list.query.clone();
                if let Some(Modal::NewTask(form)) = &mut self.modal {
                    form.extra.list = Some(list);
                }
                query.update(cx, |q, cx| q.focus(window, cx));
                cx.notify();
                return;
            }
            Some(_) => return,
            None => {}
        }
        // Só num agente: num shell, o texto seria executado como comando.
        let agent = self
            .active_task()
            .filter(|t| self.page == Page::Task && t.harness != harness::TERMINAL)
            .and_then(|_| self.active_tab())
            .filter(|tab| tab.agent || tab.step.is_some_and(|s| self.is_agent_step(s)))
            .map(|tab| tab.view.clone())
            .filter(|view| !matches!(view.read(cx).status(), Status::Exited(_)));
        let Some(view) = agent else {
            self.say("Abra o terminal de um agente para enviar um pedido salvo.", false, cx);
            return;
        };
        let list = self.new_list(Some(view), window, cx);
        let query = list.query.clone();
        self.open_modal(Modal::Prompts(list), window, cx);
        query.update(cx, |q, cx| q.focus(window, cx));
    }

    fn use_prompt(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.list_ref() else { return };
        if list.editing.is_some() {
            return;
        }
        let index = index.unwrap_or(list.index);
        let Some(prompt) = self.shown_prompts(list, cx).into_iter().nth(index) else { return };
        let Some(view) = list.to.clone() else {
            self.insert_prompt(prompt.body, window, cx);
            return;
        };
        self.close_modal(window, cx);
        let sent = view.update(cx, |v, cx| v.deliver(&prompt.body, false, cx));
        match sent {
            Delivery::Sent => self.say(format!("“{}” enviado.", prompt.name), false, cx),
            Delivery::Asking => self.say(
                "Não enviei: o agente está esperando uma resposta. Responda e tente de novo.",
                true,
                cx,
            ),
            Delivery::Closed | Delivery::Unseen => {
                self.say("Não enviei: o agente foi encerrado. Reabra e tente de novo.", true, cx)
            }
            Delivery::Draft => self.say(
                "Não enviei: há um rascunho no terminal. Envie ou apague e tente de novo.",
                true,
                cx,
            ),
        }
    }

    /// Junta ao que já estiver escrito.
    pub fn insert_prompt(&mut self, body: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::NewTask(form)) = &mut self.modal else { return };
        form.extra.list = None;
        form.error = None;
        form.prompt.update(cx, |p, cx| {
            let now = p.value().trim_end().to_string();
            let next = if now.is_empty() { body } else { format!("{now}\n\n{body}") };
            p.set_value(next, window, cx);
            p.focus(window, cx);
        });
        cx.notify();
    }

    /// "Salvar este pedido": pede só o nome.
    pub fn name_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::NewTask(form)) = &mut self.modal else { return };
        let text = form.prompt.read(cx).value().trim().to_string();
        if text.is_empty() {
            form.error = Some("Escreva o pedido antes de salvar.".into());
            cx.notify();
            return;
        }
        form.error = None;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Nome do pedido salvo"));
        let first: String = text.lines().next().unwrap_or("").chars().take(40).collect();
        input.update(cx, |i, cx| {
            i.set_value(first, window, cx);
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_named(window, cx);
            }
        });
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            form.extra.naming = Some(Naming { input, _sub: sub });
        }
        cx.notify();
    }

    fn save_named(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::NewTask(form)) = &self.modal else { return };
        let Some(naming) = &form.extra.naming else { return };
        let name = naming.input.read(cx).value().trim().to_string();
        let body = form.prompt.read(cx).value().trim().to_string();
        if name.is_empty() || body.is_empty() {
            return;
        }
        match self.store.save_prompt(None, &name, &body) {
            Ok(_) => {
                self.load_prompts(cx);
                if let Some(Modal::NewTask(form)) = &mut self.modal {
                    form.extra.naming = None;
                    form.prompt.update(cx, |p, cx| p.focus(window, cx));
                }
                self.say(format!("Pedido “{name}” salvo."), false, cx);
            }
            Err(e) => self.say(format!("Não salvei o pedido: {e:#}"), true, cx),
        }
    }

    fn edit_prompt(
        &mut self,
        prompt: Option<SavedPrompt>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Nome"));
        let body = cx.new(|cx| TextareaState::new(window, cx).placeholder("O pedido, por extenso"));
        if let Some(p) = &prompt {
            name.update(cx, |i, cx| i.set_value(p.name.clone(), window, cx));
            body.update(cx, |i, cx| i.set_value(p.body.clone(), window, cx));
        }
        let sub = cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_edit(window, cx);
            }
        });
        let Some(list) = self.prompt_list() else { return };
        list.deleting = false;
        list.editing = Some(Editing {
            id: prompt.map(|p| p.id),
            name: name.clone(),
            body,
            error: None,
            _sub: sub,
        });
        name.update(cx, |n, cx| n.focus(window, cx));
        cx.notify();
    }

    fn save_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.list_ref().and_then(|l| l.editing.as_ref()) else { return };
        let id = edit.id;
        let name = edit.name.read(cx).value().trim().to_string();
        let body = edit.body.read(cx).value().trim().to_string();
        if name.is_empty() || body.is_empty() {
            if let Some(edit) = self.prompt_list().and_then(|l| l.editing.as_mut()) {
                edit.error = Some("Dê um nome e escreva o pedido.");
            }
            cx.notify();
            return;
        }
        match self.store.save_prompt(id, &name, &body) {
            Ok(_) => {
                self.load_prompts(cx);
                self.back_out(window, cx);
            }
            Err(e) => self.say(format!("Não salvei o pedido: {e:#}"), true, cx),
        }
    }

    /// Ctrl Enter na lista.
    pub fn submit_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.list_ref().is_some_and(|l| l.editing.is_some()) {
            self.save_edit(window, cx);
        } else {
            self.use_prompt(None, window, cx);
        }
    }

    fn delete_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.highlighted(cx) else { return };
        if let Some(list) = self.prompt_list() {
            // O primeiro clique só pergunta.
            if !std::mem::replace(&mut list.deleting, true) {
                cx.notify();
                return;
            }
            list.deleting = false;
            list.index = list.index.saturating_sub(1);
            // O botão pode sumir com a linha, e levar o teclado junto.
            list.query.clone().update(cx, |q, cx| q.focus(window, cx));
        }
        if let Err(e) = self.store.remove_prompt(prompt.id) {
            self.say(format!("Não apaguei o pedido: {e:#}"), true, cx);
        }
        self.load_prompts(cx);
        cx.notify();
    }

    /// A linha compacta embaixo do campo Pedido.
    pub fn render_prompt_row(&self, form: &NewTaskForm, cx: &mut Context<Self>) -> AnyElement {
        let small = |id: SharedString, label: SharedString| {
            chip(id, false).h(px(24.)).px(px(8.)).text_size(px(12.)).child(label)
        };
        if let Some(naming) = &form.extra.naming {
            return div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(Input::new(&naming.input)))
                .child(secondary(
                    "guardar-nome",
                    "Salvar",
                    cx.listener(|this, _, window, cx| this.save_named(window, cx)),
                ))
                .child(quiet(
                    "desistir-nome",
                    "Voltar",
                    cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                ))
                .into_any_element();
        }
        let quick = self.start.prompts.iter().take(3).map(|p| {
            let body = p.body.clone();
            let name: String = p.name.chars().take(18).collect();
            small(format!("inserir-{}", p.id).into(), name.into())
                .tooltip(tip("Inserir no pedido"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.insert_prompt(body.clone(), window, cx)
                }))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(2.))
            .children(quick)
            .child(
                small("todos-os-pedidos".into(), "Todos…".into())
                    .tooltip(tip("Pedidos salvos (Ctrl Shift S)"))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_prompts(window, cx))),
            )
            .child(
                small("salvar-pedido".into(), "Salvar este".into())
                    .tooltip(tip("Salvar este pedido"))
                    .on_click(cx.listener(|this, _, window, cx| this.name_prompt(window, cx))),
            )
            .into_any_element()
    }

    pub fn render_prompts(&self, list: &PromptList, cx: &mut Context<Self>) -> AnyElement {
        let frame = div().p(px(20.)).flex().flex_col().gap(px(12.));
        let title =
            |t: &'static str| div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(t);
        if let Some(edit) = &list.editing {
            return frame
                .child(title(if edit.id.is_some() { "Editar pedido" } else { "Novo pedido" }))
                .child(Input::new(&edit.name))
                .child(Textarea::new(&edit.body).h(px(140.)))
                .children(edit.error.map(|e| div().text_size(px(13.)).text_color(coral()).child(e)))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(quiet(
                            "voltar-da-edicao",
                            "Voltar",
                            cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                        ))
                        .child(
                            primary(
                                "salvar-edicao",
                                "Salvar",
                                cx.listener(|this, _, window, cx| this.save_edit(window, cx)),
                            )
                            .tooltip(tip("Salvar (Ctrl Enter)")),
                        ),
                )
                .into_any_element();
        }
        let shown = self.shown_prompts(list, cx);
        let empty = shown.is_empty();
        let current = shown.get(list.index).cloned();
        let rows = shown.into_iter().enumerate().map(|(i, p)| {
            let on = i == list.index;
            let preview: String = p.body.split_whitespace().collect::<Vec<_>>().join(" ");
            div()
                .id(("pedido", p.id as u64))
                .flex_none()
                .h(px(46.))
                .px(px(10.))
                .rounded(px(7.))
                .flex()
                .flex_col()
                .justify_center()
                .cursor_pointer()
                .when(on, |d| d.bg(selected()))
                .when(!on, |d| d.hover(|s| s.bg(hover())))
                .child(div().truncate().text_size(px(13.5)).child(p.name))
                .child(div().truncate().text_size(px(12.)).text_color(faint()).child(preview))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.use_prompt(Some(i), window, cx)),
                )
        });
        let what: SharedString = match &list.to {
            Some(_) => "Enter envia ao agente.".into(),
            None => "Enter insere no pedido.".into(),
        };
        let deleting = list.deleting && current.is_some();
        frame
            .child(title("Pedidos salvos"))
            .child(Input::new(&list.query))
            .child(
                div()
                    .id("lista-pedidos")
                    .max_h(px(210.))
                    .overflow_y_scroll()
                    .track_scroll(&list.scroll)
                    .flex()
                    .flex_col()
                    .children(rows)
                    .when(empty, |d| {
                        let text = if self.start.prompts.is_empty() {
                            "Nenhum pedido salvo. Crie o primeiro em Novo."
                        } else {
                            "Nenhum pedido com esse texto."
                        };
                        d.child(div().p(px(10.)).text_size(px(13.)).text_color(muted()).child(text))
                    }),
            )
            .child(div().text_size(px(12.)).text_color(faint()).child(what))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(secondary(
                        "novo-pedido",
                        "Novo",
                        cx.listener(|this, _, window, cx| this.edit_prompt(None, window, cx)),
                    ))
                    .when_some(current, |d, current| {
                        d.child(quiet(
                            "editar-pedido",
                            "Editar",
                            cx.listener(move |this, _, window, cx| {
                                this.edit_prompt(Some(current.clone()), window, cx)
                            }),
                        ))
                        .child(
                            quiet(
                                "apagar-pedido",
                                if deleting { "Apagar mesmo?" } else { "Apagar" },
                                cx.listener(|this, _, window, cx| this.delete_prompt(window, cx)),
                            )
                            .when(deleting, |d| d.text_color(coral())),
                        )
                    })
                    .child(div().flex_1())
                    .child(quiet(
                        "fechar-pedidos",
                        if list.to.is_some() { "Fechar" } else { "Voltar" },
                        cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                    )),
            )
            .into_any_element()
    }
}
