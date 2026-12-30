//! Tela de agentes: comando, argumentos, uso só da assinatura e o que cada CLI oferece.

use std::path::PathBuf;

use gpui::{
    div, prelude::*, px, AnyElement, Context, Div, Entity, FontWeight, SharedString, Subscription,
    Task as Job, Window,
};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    switch::Switch,
};

use gpui_kit_assets::IconName as Lucide;

use super::{theme::*, widgets::*, workspace::*};
use crate::harness::{
    self,
    version::{self, Version},
    Capability, Harness, Origin, Support,
};

pub struct HarnessForm {
    pub id: String,
    /// Só os agentes criados pela pessoa têm nome editável.
    name: Option<Entity<InputState>>,
    pub command: Entity<InputState>,
    pub args: Entity<InputState>,
    _subs: Vec<Subscription>,
}

/// Uma versão pedida pela pessoa, e de qual programa.
pub struct VersionCheck {
    pub path: PathBuf,
    /// `None` enquanto o programa não responde.
    pub answer: Option<Version>,
    /// Descartada junto com o pedido, e a resposta se perde com ela.
    _job: Job<()>,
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
            if moved {
                self.versions.remove(id);
                h.observe = None;
            }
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

    /// O clique é o consentimento: nada mais nesta tela executa um agente.
    pub fn check_version(&mut self, id: &str, cx: &mut Context<Self>) {
        let reading = self.versions.get(id).is_some_and(|c| c.answer.is_none());
        let Some(path) = self.installed.as_ref().and_then(|m| m.get(id)).cloned() else { return };
        let Some(h) = self.harnesses.iter().find(|h| h.id == id && h.tells_version()) else {
            return;
        };
        if reading {
            return;
        }
        let (h, key) = (h.clone(), id.to_string());
        let job = cx.spawn(async move |this, cx| {
            let answer = cx
                .background_spawn(async move {
                    version::probe(&h, harness::login_path(), version::TIMEOUT)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(check) = this.versions.get_mut(&key) {
                    check.answer = Some(answer);
                    cx.notify();
                }
            })
            .ok();
        });
        self.versions.insert(id.into(), VersionCheck { path, answer: None, _job: job });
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
        self.versions.remove(id);
        self.save_harnesses(cx);
    }

    fn toggle_observation(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        let checked = self.versions.get(id).and_then(|check| match &check.answer {
            Some(Version::Found(version)) => self
                .harnesses
                .iter()
                .find(|h| h.id == id)
                .and_then(|h| harness::observe::checked(h, &check.path, version)),
            _ => None,
        });
        if let Some(h) = self.harnesses.iter_mut().find(|h| h.id == id) {
            if on && checked.is_none() {
                return;
            }
            h.observe = if on { checked } else { None };
            self.save_harnesses(cx);
        }
    }

    fn render_observation(&self, h: &Harness, cx: &mut Context<Self>) -> Div {
        let supported = self.versions.get(&h.id).is_some_and(|check| match &check.answer {
            Some(Version::Found(version)) => {
                harness::observe::checked(h, &check.path, version).is_some()
            }
            _ => false,
        });
        let note = if h.id == "codex" {
            "Codex: observação indisponível. A ativação só para esta execução ainda não foi validada."
        } else if supported || h.observe.is_some() {
            "Observar pedidos e fim de turno. Não responde nem aprova ações. Desligar também cala abas abertas."
        } else {
            "Observação desligada. Verifique a versão; contrato conferido: Claude Code 2.1.358."
        };
        let id = h.id.clone();
        facts()
            .when(h.id == "claude", |d| {
                d.child(
                    Switch::new(format!("observar-{}", h.id))
                        .checked(h.observe.is_some())
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            this.toggle_observation(&id, *on, cx);
                        })),
                )
            })
            .child(note)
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
                    .child(
                        div()
                            .mt(px(8.))
                            .mb(px(18.))
                            .max_w(px(620.))
                            .text_size(px(12.5))
                            .line_height(px(19.))
                            .text_color(faint())
                            .child(
                                "“Verificado” quer dizer que o fabricante documenta o recurso, \
                                 não que a sua versão foi testada nem que o Enxame já o usa. \
                                 Ver a versão executa o agente só com --version.",
                            ),
                    )
                    .children(rows)
                    .child(self.render_shell()),
            )
            .into_any_element()
    }

    /// O shell da pessoa, só para constar: aqui não há o que configurar.
    fn render_shell(&self) -> AnyElement {
        let h = harness::terminal();
        div()
            .py(px(16.))
            .border_t_1()
            .border_color(line())
            .flex()
            .gap(px(14.))
            .child(harness_tile(&h, 34.))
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
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(h.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(MONO)
                                    .text_size(px(11.5))
                                    .text_color(faint())
                                    .child(h.command.clone()),
                            ),
                    )
                    .child(facts().child("Do seu sistema").child("·").child("versão desconhecida"))
                    .child(capabilities(&h)),
            )
            .into_any_element()
    }

    /// De onde vem a configuração e, se a pessoa pedir, a versão.
    fn render_origin(&self, h: &Harness, cx: &mut Context<Self>) -> Div {
        let origin = match h.origin() {
            Origin::Factory => "De fábrica".to_string(),
            Origin::Changed(fields) => format!("Personalizado: {}", fields.join(", ")),
            Origin::Yours => "Criado por você".to_string(),
        };
        let found = self.installed.as_ref().is_some_and(|m| m.contains_key(&h.id));
        let row = facts().child(origin).child("·");
        let check = self.versions.get(&h.id);
        let said = match check.map(|c| &c.answer) {
            _ if !h.tells_version() => "versão desconhecida: o comando não é o de fábrica".into(),
            _ if !found => "versão desconhecida".into(),
            Some(None) => "lendo a versão…".into(),
            Some(Some(Version::Found(text))) => format!("versão {text}"),
            Some(Some(Version::Missing)) => "versão desconhecida: não achei o programa".into(),
            Some(Some(Version::Slow)) => "versão desconhecida: demorou demais".into(),
            Some(Some(Version::Unclear)) => "versão desconhecida: ele não informou".into(),
            None => "versão não lida".into(),
        };
        let again = match check.map(|c| &c.answer) {
            Some(None) => None,
            Some(Some(_)) => Some("Ler de novo"),
            None => Some("Verificar versão"),
        };
        let id = h.id.clone();
        row.child(div().min_w_0().truncate().child(said)).when_some(
            again.filter(|_| found && h.tells_version()),
            |d, label| {
                let key = format!("versao-{id}");
                d.child(
                    link(key.clone(), label)
                        .debug_selector(|| key)
                        .on_click(cx.listener(move |this, _, _, cx| this.check_version(&id, cx))),
                )
            },
        )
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
                    )
                    .child(self.render_origin(h, cx))
                    .when(h.is_official() && matches!(h.id.as_str(), "claude" | "codex"), |d| {
                        d.child(self.render_observation(h, cx))
                    })
                    .child(capabilities(h)),
            )
            .into_any_element()
    }
}

fn facts() -> Div {
    div().flex().items_center().gap(px(8.)).text_size(px(12.5)).text_color(muted())
}

fn link(id: impl Into<SharedString>, label: &'static str) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .px(px(4.))
        .rounded(px(4.))
        .cursor_pointer()
        .text_color(text())
        .underline()
        .hover(|s| s.bg(hover()))
        .tab_index(0)
        .focus_visible(ring)
        .child(label)
}

/// Os quatro recursos, um por linha: estado, explicação e a página que o descreve.
fn capabilities(h: &Harness) -> Div {
    let c = h.capabilities();
    let line = |name: &'static str, c: Capability| {
        let (state, color) = match c.support {
            Support::Verified(_) => ("Verificado", green()),
            Support::Unknown => ("Desconhecido", muted()),
            Support::Absent => ("Ausente", faint()),
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_none().w(px(110.)).text_color(muted()).child(name))
            .child(div().flex_none().w(px(90.)).text_color(color).child(state))
            .child(div().min_w_0().truncate().text_color(faint()).child(c.note))
            .when_some(
                match c.support {
                    Support::Verified(source) => Some(source),
                    _ => None,
                },
                |d, source| {
                    d.child(
                        link(format!("fonte-{}-{name}", h.id), "fonte")
                            .tooltip(plain_tip(source))
                            .on_click(move |_, _, cx| cx.open_url(source)),
                    )
                },
            )
    };
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .text_size(px(12.5))
        .child(line("Modelo", c.model))
        .child(line("ID de sessão", c.session))
        .child(line("Eventos", c.events))
        .child(line("Uso", c.usage))
}
