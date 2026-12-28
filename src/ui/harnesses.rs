//! Tela de agentes: comando, argumentos e uso só da assinatura.

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, SharedString, Subscription,
    Window,
};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    switch::Switch,
};

use gpui_kit_assets::IconName as Lucide;

use super::{theme::*, widgets::*, workspace::*};
use crate::harness::{self, Harness};

pub struct HarnessForm {
    id: String,
    /// Só os agentes criados pela pessoa têm nome editável.
    name: Option<Entity<InputState>>,
    command: Entity<InputState>,
    args: Entity<InputState>,
    _subs: Vec<Subscription>,
}

impl Workspace {
    pub fn show_harnesses(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Harnesses;
        self.forms = self.harnesses.clone().iter().map(|h| self.form(h, window, cx)).collect();
        self.detect(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn form(&self, h: &Harness, window: &mut Window, cx: &mut Context<Self>) -> HarnessForm {
        let custom = !harness::builtin().iter().any(|b| b.id == h.id);
        let mut input = |value: String, hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(hint))
        };
        let name = custom.then(|| input(h.name.clone(), "Nome", cx));
        let command = input(h.command.clone(), "comando", cx);
        let args = input(harness::join_args(&h.args), "Argumentos extras", cx);
        let subs = [name.clone(), Some(command.clone()), Some(args.clone())]
            .into_iter()
            .flatten()
            .map(|field| {
                let id = h.id.clone();
                cx.subscribe(&field, move |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.apply_form(&id, cx);
                    }
                })
            })
            .collect();
        HarnessForm { id: h.id.clone(), name, command, args, _subs: subs }
    }

    fn apply_form(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(form) = self.forms.iter().find(|f| f.id == id) else { return };
        let name = form.name.as_ref().map(|n| n.read(cx).value().trim().to_string());
        let command = form.command.read(cx).value().trim().to_string();
        let args = harness::split_args(&form.args.read(cx).value());
        if let Some(h) = self.harnesses.iter_mut().find(|h| h.id == id) {
            if let Some(name) = name.filter(|n| !n.is_empty()) {
                h.name = name;
            }
            let moved = h.command != command;
            h.command = command;
            h.args = args;
            self.save_harnesses(cx);
            if moved {
                self.detect(cx);
            }
        }
    }

    fn save_harnesses(&mut self, cx: &mut Context<Self>) {
        let file = self.paths.config.join("harnesses.json");
        if let Err(e) = harness::save(&file, &self.harnesses) {
            self.say(format!("Não consegui salvar: {e:#}"), true, cx);
        }
        cx.notify();
    }

    fn add_harness(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = (1..)
            .map(|n| format!("proprio-{n}"))
            .find(|id| !self.harnesses.iter().any(|h| h.id == *id))
            .unwrap();
        let h = Harness { id, name: "Novo agente".into(), ..Default::default() };
        let form = self.form(&h, window, cx);
        form.command.update(cx, |c, cx| c.focus(window, cx));
        self.forms.push(form);
        self.harnesses.push(h);
        self.save_harnesses(cx);
    }

    fn remove_harness(&mut self, id: &str, cx: &mut Context<Self>) {
        let used = |flow: &crate::flow::model::Flow| flow.steps.iter().any(|s| s.harness == id);
        if self.flows.iter().any(|f| used(&f.flow)) || self.runs.values().any(|r| used(&r.run.flow))
        {
            self.say("Há fluxos usando este agente. Troque-o neles antes.", false, cx);
            return;
        }
        if self.tasks.iter().chain(&self.archive.list).any(|t| t.harness == id) {
            self.say("Há terminais usando este agente. Remova-os antes.", false, cx);
            return;
        }
        self.harnesses.retain(|h| h.id != id);
        self.forms.retain(|f| f.id != id);
        self.save_harnesses(cx);
    }

    pub fn render_harnesses(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self
            .forms
            .iter()
            .filter_map(|form| {
                let h = self.harnesses.iter().find(|h| h.id == form.id)?;
                Some(self.render_harness(form, h, cx))
            })
            .collect::<Vec<_>>();
        div()
            .id("agentes")
            .size_full()
            .bg(base())
            .overflow_y_scroll()
            .child(
                div()
                    .max_w(px(860.))
                    .px(px(36.))
                    .py(px(30.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Agentes"),
                            )
                            .child(secondary(
                                "adicionar-agente",
                                "Adicionar agente",
                                cx.listener(|this, _, window, cx| this.add_harness(window, cx)),
                            )),
                    )
                    .child(
                        div()
                            .mt(px(8.))
                            .mb(px(18.))
                            .max_w(px(620.))
                            .text_size(px(13.5))
                            .line_height(px(21.))
                            .text_color(muted())
                            .child(
                                "O Enxame abre o programa oficial de cada um, com o login que \
                                 você já fez nele. Com “Só assinatura” ligado, as chaves de API \
                                 do seu ambiente ficam escondidas do agente, para ele não \
                                 cobrar por uso.",
                            ),
                    )
                    .children(rows),
            )
            .into_any_element()
    }

    fn render_harness(
        &self,
        form: &HarnessForm,
        h: &Harness,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let found = self.installed.as_ref().map(|m| m.get(&h.id));
        let (place, color): (SharedString, _) = match found {
            None => ("procurando…".into(), faint()),
            Some(Some(path)) => (path.to_string_lossy().into_owned().into(), faint()),
            Some(None) if h.command.is_empty() => ("diga qual é o comando".into(), text()),
            Some(None) => ("não instalado".into(), coral()),
        };
        let (id, id2, id3) = (h.id.clone(), h.id.clone(), h.id.clone());
        let title = match &form.name {
            Some(name) => div().w(px(200.)).child(Input::new(name)).into_any_element(),
            None => div()
                .text_size(px(14.5))
                .font_weight(FontWeight::MEDIUM)
                .child(h.name.clone())
                .into_any_element(),
        };
        let key = |s: &str| SharedString::from(format!("{s}-{}", h.id));
        div()
            .py(px(16.))
            .border_t_1()
            .border_color(line())
            .flex()
            .gap(px(14.))
            .child(harness_tile(h, 34.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .min_h(px(34.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(title)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(MONO)
                                    .text_size(px(11.5))
                                    .text_color(color)
                                    .child(place),
                            )
                            .when(!h.api_env.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(muted())
                                        .child("Só assinatura"),
                                )
                                .child(
                                    Switch::new(key("assinatura"))
                                        .checked(h.subscription_only)
                                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                            if let Some(h) =
                                                this.harnesses.iter_mut().find(|h| h.id == id)
                                            {
                                                h.subscription_only = *on;
                                                this.save_harnesses(cx);
                                            }
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .id(key("repete-texto"))
                                    .text_size(px(12.5))
                                    .text_color(muted())
                                    .tooltip(tip(
                                        "Ligue se este agente tem o próprio Ralph Loop. O Enxame \
                                         não começa outro por cima.",
                                    ))
                                    .child("Já repete sozinho"),
                            )
                            .child(Switch::new(key("repete")).checked(h.own_loop).on_click(
                                cx.listener(move |this, on: &bool, _, cx| {
                                    if let Some(h) = this.harnesses.iter_mut().find(|h| h.id == id3)
                                    {
                                        h.own_loop = *on;
                                        this.save_harnesses(cx);
                                    }
                                }),
                            ))
                            .when(form.name.is_some(), |d| {
                                d.child(icon_button(
                                    key("apagar"),
                                    Lucide::Trash,
                                    "Remover agente",
                                    cx.listener(move |this, _, _, cx| {
                                        this.remove_harness(&id2, cx)
                                    }),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .font_family(MONO)
                            .child(div().w(px(200.)).child(Input::new(&form.command)))
                            .child(div().flex_1().child(Input::new(&form.args))),
                    ),
            )
            .into_any_element()
    }
}
