//! Janelas sobrepostas: novo terminal, abrir projeto e confirmações.

use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    div, prelude::*, px, AnimationExt as _, AnyElement, ClickEvent, Context, Entity, FontWeight,
    KeyDownEvent, MouseButton, PathPromptOptions, SharedString, Subscription, Window,
};
use gpui_component::{
    input::{IndentInline, Input, InputEvent, InputState, OutdentInline, Textarea, TextareaState},
    switch::Switch,
    FocusTrapElement as _, Icon, IconName,
};
use gpui_kit_assets::IconName as Lucide;

use super::{
    commands::Panel,
    compare::{compare_note, Extra},
    issues::IssuePicker,
    kanban_forms::{CardForm, ColumnsForm},
    motion,
    palette::Palette,
    prompts::PromptList,
    theme::*,
    widgets::*,
    workspace::*,
};
use crate::{
    flow::{model::Kind, work},
    git, harness,
};

pub enum Modal {
    NewTask(NewTaskForm),
    Record(String),
    AddProject(ProjectForm),
    /// `lost` é `None` enquanto confere o que se perderia.
    RemoveTask {
        id: i64,
        lost: Option<git::Loss>,
        busy: bool,
    },
    /// `back` é a janela que estava aberta; volta se a pessoa desistir de sair.
    ConfirmQuit {
        working: usize,
        back: Option<Box<Modal>>,
    },
    RemoveFlow(i64),
    Palette(Palette),
    /// Pedidos salvos, para enviar a um agente aberto.
    Prompts(PromptList),
    Comandos(Panel),
    ConfirmArchive(i64),
    /// Uma tarefa do quadro.
    Card(CardForm),
    CardIssues(IssuePicker),
    Columns(ColumnsForm),
}

/// De onde a cópia partiria, como a pessoa vê antes de criar.
pub enum Base {
    Loading,
    Ready(git::Preview),
    Failed(SharedString),
}

pub struct NewTaskForm {
    pub prompt: Entity<TextareaState>,
    pub name: Entity<InputState>,
    pub project: i64,
    pub harness: String,
    /// Em vez de um agente só, um fluxo inteiro.
    pub flow: Option<i64>,
    pub ralph: Option<QuickRalph>,
    /// Comandos que preparam cada cópia do projeto, um por linha; só os fluxos usam.
    pub setup: Entity<TextareaState>,
    /// O remoto do projeto, para a revisão do preparo. `None` enquanto não foi lido.
    pub origin: Option<Option<String>>,
    /// O resumo da receita que a pessoa já aprovou neste projeto.
    pub approved: Option<String>,
    /// Pedidos só quando o git ainda não sabe quem assina os commits.
    pub author_name: Entity<InputState>,
    pub author_email: Entity<InputState>,
    pub needs_author: bool,
    /// Vazio: o padrão do agente. Os botões só preenchem este campo.
    pub model: Entity<InputState>,
    pub models: Vec<String>,
    pub worktree: bool,
    /// Sem repositório com commits não há de onde tirar um worktree.
    pub can_isolate: bool,
    /// Ainda consultando o git do projeto: `can_isolate` pode ser do anterior.
    pub checking: bool,
    pub base: Base,
    /// O pedido de prévia que vale; a resposta de um anterior é descartada.
    base_ask: u64,
    pub busy: bool,
    /// Ligado quando a pessoa fecha a janela com a criação em andamento.
    pub cancel: git::Cancel,
    pub error: Option<SharedString>,
    pub extra: Extra,
    _subs: [Subscription; 3],
}

pub struct QuickRalph {
    pub command: Entity<InputState>,
    pub attempts: Entity<InputState>,
    pub minutes: Entity<InputState>,
    pub confirmed: Option<String>,
    _subs: Vec<Subscription>,
}

impl NewTaskForm {
    /// Se abrir agora criaria uma cópia do projeto.
    pub fn isolates(&self) -> bool {
        self.can_isolate
            && (self.flow.is_some()
                || self.ralph.is_some()
                || self.worktree
                || self.extra.count() > 1)
    }

    /// O commit que está na tela.
    pub fn shown_base(&self) -> Option<String> {
        match &self.base {
            Base::Ready(p) => Some(p.base.clone()),
            _ => None,
        }
    }

    /// Uma tela de dentro, como a de issues, tem o próprio Enter.
    fn base_failed(&self) -> bool {
        let inside = self.extra.issues.is_some() || self.extra.list.is_some();
        !inside
            && !self.busy
            && !self.checking
            && self.isolates()
            && matches!(self.base, Base::Failed(_))
    }

    /// Só cria uma cópia de uma base que a pessoa pôde ver.
    pub fn waits_for_base(&self) -> bool {
        self.isolates() && self.shown_base().is_none()
    }
}

pub struct ProjectForm {
    pub path: Entity<InputState>,
    pub error: Option<SharedString>,
    _sub: Subscription,
}

impl Workspace {
    pub fn open_modal(&mut self, modal: Modal, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = Some(modal);
        window.focus(&self.modal_focus, cx);
        cx.notify();
    }

    pub fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.back_out(window, cx) {
            return;
        }
        let closed = self.modal.take();
        if let Some(Modal::NewTask(form)) = &closed {
            if form.busy {
                form.cancel.set();
                self.kanban.starting = None;
            }
        }
        if let Some(Modal::ConfirmQuit { back: Some(back), .. }) = closed {
            self.open_modal(*back, window, cx);
        } else if closed.is_some() {
            self.focus_terminal(window, cx);
            cx.notify();
        }
    }

    pub fn open_new_task(
        &mut self,
        project: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = project
            .or_else(|| self.active_task().map(|t| t.project_id))
            .or_else(|| self.projects.first().map(|p| p.id));
        let Some(project) = project else {
            self.open_add_project(window, cx);
            return;
        };
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Ex.: corrigir o cálculo do frete quando o carrinho está vazio")
        });
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Opcional"));
        let sub = cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit(window, cx);
            }
        });
        // Repete a última escolha; senão, o terminal puro.
        let harness = self
            .usual_harness()
            .filter(|h| self.is_installed(h))
            .unwrap_or_else(|| harness::TERMINAL.into());
        let model = cx.new(|cx| InputState::new(window, cx).placeholder("Outro modelo"));
        let model_sub = cx.subscribe_in(
            &model,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        );
        let setup = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder("cp \"$PROJETO/.env\" .\nnpm install")
        });
        // A revisão acompanha o que está escrito.
        let setup_sub = cx.subscribe_in(&setup, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut plain = |hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let author_name = plain("Seu nome", cx);
        let author_email = plain("Seu e-mail", cx);
        let form = NewTaskForm {
            flow: None,
            ralph: None,
            setup,
            origin: None,
            approved: None,
            author_name,
            author_email,
            needs_author: false,
            prompt,
            name: name.clone(),
            project,
            harness: harness.clone(),
            model,
            models: vec![],
            worktree: true,
            can_isolate: true,
            checking: false,
            base: Base::Loading,
            base_ask: 0,
            busy: false,
            cancel: Default::default(),
            error: None,
            extra: Extra::default(),
            _subs: [sub, model_sub, setup_sub],
        };
        self.load_prompts(cx);
        self.open_modal(Modal::NewTask(form), window, cx);
        self.choose_harness(harness, window, cx);
        self.choose_project(project, window, cx);
        name.update(cx, |n, cx| n.focus(window, cx));
    }

    pub fn open_ralph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_task(None, window, cx);
        let candidate = self
            .harnesses
            .iter()
            .find(|h| self.is_installed(&h.id) && !h.own_loop)
            .map(|h| h.id.clone());
        let field = |value: &str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        let quick = QuickRalph {
            command: field("", window, cx),
            attempts: field("3", window, cx),
            minutes: field("60", window, cx),
            confirmed: None,
            _subs: vec![],
        };
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            form.ralph = Some(quick);
            form.harness = candidate.unwrap_or_default();
            form.prompt.update(cx, |p, cx| p.focus(window, cx));
            let quick = form.ralph.as_mut().unwrap();
            let fields = [
                &quick.command,
                &quick.attempts,
                &quick.minutes,
                &form.name,
                &form.author_name,
                &form.author_email,
            ];
            quick._subs = fields
                .into_iter()
                .map(|field| {
                    cx.subscribe_in(field, window, |_, _, event: &InputEvent, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                    })
                })
                .collect();
            quick._subs.push(cx.subscribe_in(
                &form.prompt,
                window,
                |_, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                },
            ));
        }
        cx.notify();
    }

    fn ralph_fingerprint(&self, form: &NewTaskForm, cx: &gpui::App) -> String {
        let r = form.ralph.as_ref().unwrap();
        format!(
            "{:?}",
            (
                form.project,
                &form.harness,
                form.shown_base(),
                form.prompt.read(cx).value(),
                form.name.read(cx).value(),
                r.command.read(cx).value(),
                r.attempts.read(cx).value(),
                r.minutes.read(cx).value(),
                form.setup.read(cx).value(),
                form.author_name.read(cx).value(),
                form.author_email.read(cx).value()
            )
        )
    }

    fn submit_ralph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::NewTask(form)) = &self.modal else { return };
        if form.busy || form.checking || form.waits_for_base() {
            return;
        }
        let Some(r) = &form.ralph else { return };
        let request = form.prompt.read(cx).value().trim().to_string();
        let command = r.command.read(cx).value().trim().to_string();
        let attempts = r.attempts.read(cx).value().parse::<u32>().unwrap_or(0);
        let minutes = r.minutes.read(cx).value().parse::<u32>().unwrap_or(0);
        let flow = crate::flow::model::ralph_with(&form.harness, &command, attempts, minutes);
        let author = (
            form.author_name.read(cx).value().trim().to_string(),
            form.author_email.read(cx).value().trim().to_string(),
        );
        let error = flow.refuses(&request).or_else(|| {
            if command.is_empty() {
                Some("Diga o comando de teste.".into())
            } else if !form.can_isolate {
                Some("O Ralph precisa de um projeto com git e pelo menos um commit.".into())
            } else if !self.is_installed(&form.harness)
                || form.harness.is_empty()
                || form.harness == harness::TERMINAL
            {
                Some("Escolha um agente instalado.".into())
            } else if self.setup_unapproved(form, cx) {
                Some("Revise e aprove o preparo antes de começar.".into())
            } else if form.needs_author && (author.0.is_empty() || !author.1.contains('@')) {
                Some("Diga o nome e o e-mail que assinam os commits.".into())
            } else {
                flow.rival_loop(|id| self.harness(id))
            }
        });
        let stamp = self.ralph_fingerprint(form, cx);
        let confirmed = r.confirmed.as_ref() == Some(&stamp);
        let (project, name, base, cancel, setup, needs_author) = (
            form.project,
            form.name.read(cx).value().trim().to_string(),
            form.shown_base(),
            form.cancel.clone(),
            form.setup.read(cx).value().trim().to_string(),
            form.needs_author,
        );
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            form.error = error.clone().map(Into::into);
            if error.is_none() {
                form.ralph.as_mut().unwrap().confirmed = Some(stamp);
                form.busy = confirmed;
            }
        }
        cx.notify();
        if error.is_some() || !confirmed {
            return;
        }
        let Some(base) = base else { return };
        if let Err(e) = self.store.set_setup(project, &setup) {
            self.new_task_failed(format!("Não consegui salvar: {e:#}"), cx);
            return;
        }
        if let Some(p) = self.projects.iter_mut().find(|p| p.id == project) {
            p.setup = setup;
        }
        self.start_flow_task(
            project,
            flow,
            request,
            name,
            needs_author.then_some(author),
            base,
            cancel,
            true,
            window,
            cx,
        );
    }

    fn render_quick_ralph(&self, form: &NewTaskForm, cx: &mut Context<Self>) -> AnyElement {
        let r = form.ralph.as_ref().unwrap();
        let confirmed = r.confirmed.as_ref() == Some(&self.ralph_fingerprint(form, cx));
        let agents = self
            .harnesses
            .iter()
            .filter(|h| self.is_installed(&h.id) && !h.own_loop)
            .map(|h| {
                let id = h.id.clone();
                chip(SharedString::from(format!("ralph-agente-{id}")), form.harness == id)
                    .child(h.name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(Modal::NewTask(f)) = &mut this.modal {
                            f.harness = id.clone();
                        }
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();
        let fields = div().id("campos-ralph").max_h(px(420.)).overflow_y_scroll().flex().flex_col().gap(px(10.))
            .child(heading("Começar Ralph"))
            .child(hint("O shell continua aberto. O agente trabalha numa cópia própria e repete até o teste passar ou atingir o limite."))
            .child(line_of("Objetivo","obrigatório",Textarea::new(&form.prompt).h(px(64.))))
            .child(line_of("Agente","",options(agents)))
            .child(line_of("Teste","comando no shell",Input::new(&r.command)))
            .child(line_of("Tentativas","1 a 20",Input::new(&r.attempts)))
            .child(line_of("Prazo","minutos, 1 a 1440",Input::new(&r.minutes)))
            .child(line_of("Nome","opcional",Input::new(&form.name)))
            .child(line_of("Base","",render_base(form)))
            .child(div().text_size(px(12.)).text_color(muted()).child(format!("Cópia: .enxame/{} · branch enxame/{} (o Git escolhe um sufixo se já existir)",git::slug(&task_title(form.name.read(cx).value().as_ref(),form.prompt.read(cx).value().as_ref(),"Ralph")),git::slug(&task_title(form.name.read(cx).value().as_ref(),form.prompt.read(cx).value().as_ref(),"Ralph")))))
            .child(line_of("Preparo","opcional",Textarea::new(&form.setup).h(px(48.))))
            .child(self.render_setup_review(form,cx))
            .when(form.needs_author,|d|d.child(line_of("Autor","",Input::new(&form.author_name))).child(line_of("E-mail","",Input::new(&form.author_email))))
            .when(confirmed,|d|d.child(div().child(heading("Confira antes de iniciar")).child(format!("Agente: {}\nTeste: {}\nTentativas: {} · prazo: {} min\nBase: {}",form.harness,r.command.read(cx).value(),r.attempts.read(cx).value(),r.minutes.read(cx).value(),form.shown_base().unwrap_or_default()))))
            .children(form.error.clone().map(error_line))
;
        div()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(fields)
            .child(
                footer()
                    .justify_end()
                    .child(quiet(
                        "cancelar",
                        "Cancelar",
                        cx.listener(|this, _, w, cx| this.close_modal(w, cx)),
                    ))
                    .child(
                        primary(
                            "conferir-ralph",
                            if form.busy {
                                "Abrindo…"
                            } else if confirmed {
                                "Iniciar Ralph"
                            } else {
                                "Conferir comando e base"
                            },
                            cx.listener(|this, _, w, cx| this.submit(w, cx)),
                        )
                        .debug_selector(|| "conferir-ralph".into()),
                    ),
            )
            .into_any_element()
    }

    pub fn open_new_task_with_flow(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_new_task(None, window, cx);
        self.choose_flow(id, window, cx);
    }

    pub(super) fn choose_flow(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            let isolated = form.isolates();
            form.flow = Some(id);
            form.extra.compare = false;
            form.extra.agents.clear();
            form.error = None;
            // Num fluxo o pedido é obrigatório: já deixa o cursor nele.
            form.prompt.update(cx, |p, cx| p.focus(window, cx));
            if !isolated && form.isolates() {
                self.load_base(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn choose_harness(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Volta ao modelo usado da última vez com este agente.
        let last = self.tasks.iter().rev().find(|t| t.harness == id);
        let model = last.and_then(|t| t.model.clone()).unwrap_or_default();
        let models = self.harness(&id).models();
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            form.harness = id;
            form.flow = None;
            form.error = None;
            form.models = models;
            form.model.update(cx, |m, cx| m.set_value(model, window, cx));
        }
        cx.notify();
    }

    pub(super) fn choose_project(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(id).cloned() else { return };
        let path = project.path;
        // Sem conseguir ler a aprovação, pede outra.
        let approved = self.store.setup_approval(id).ok().flatten();
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            form.project = id;
            form.checking = true;
            form.base = Base::Loading;
            // O que ainda vier é do projeto anterior.
            form.base_ask = 0;
            form.setup.update(cx, |s, cx| s.set_value(project.setup, window, cx));
            form.approved = approved;
        }
        self.load_origin(cx);
        let work = cx.background_spawn(async move {
            (git::head_commit(&path).is_ok(), git::has_identity(&path))
        });
        cx.spawn(async move |this, cx| {
            let (ok, signed) = work.await;
            this.update(cx, |this, cx| {
                if let Some(Modal::NewTask(form)) = &mut this.modal {
                    if form.project == id {
                        form.checking = false;
                        form.can_isolate = ok;
                        form.worktree = ok;
                        form.needs_author = ok && !signed;
                        if ok {
                            this.load_base(cx);
                        }
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// O "Novo terminal", mesmo coberto pela pergunta de sair.
    pub(super) fn new_task_form(&mut self) -> Option<&mut NewTaskForm> {
        match &mut self.modal {
            Some(Modal::NewTask(form)) => Some(form),
            Some(Modal::ConfirmQuit { back: Some(back), .. }) => match back.as_mut() {
                Modal::NewTask(form) => Some(form),
                _ => None,
            },
            _ => None,
        }
    }

    /// Lê o remoto do projeto escolhido, que faz parte do que a pessoa aprova.
    pub(super) fn load_origin(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.new_task_form() else { return };
        form.origin = None;
        let project = form.project;
        let Some(path) = self.project(project).map(|p| p.path.clone()) else { return };
        let work = cx.background_spawn(async move { git::origin(&path) });
        cx.spawn(async move |this, cx| {
            let origin = work.await;
            this.update(cx, |this, cx| {
                if let Some(form) = this.new_task_form().filter(|f| f.project == project) {
                    form.origin = Some(origin);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// O resumo do preparo que está no campo; `None` com o campo vazio ou antes de ler o
    /// remoto.
    fn setup_digest(&self, form: &NewTaskForm, cx: &gpui::App) -> Option<String> {
        let setup = form.setup.read(cx).value();
        let project = self.project(form.project)?;
        let origin = form.origin.as_ref()?;
        (!setup.trim().is_empty())
            .then(|| work::digest(&project.path, origin.as_deref(), setup.trim()))
    }

    /// Se o que está no campo ainda precisa da aprovação da pessoa.
    pub(super) fn setup_unapproved(&self, form: &NewTaskForm, cx: &gpui::App) -> bool {
        !form.setup.read(cx).value().trim().is_empty()
            && (form.origin.is_none() || self.setup_digest(form, cx) != form.approved)
    }

    /// Grava a receita que está na tela e a aprovação dela.
    fn approve_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::NewTask(form)) = &self.modal else { return };
        let Some(digest) = self.setup_digest(form, cx) else { return };
        let (project, setup) = (form.project, form.setup.read(cx).value().trim().to_string());
        let saved = self
            .store
            .set_setup(project, &setup)
            .and_then(|_| self.store.approve_setup(project, &digest));
        if let Some(p) = self.projects.iter_mut().find(|p| p.id == project) {
            p.setup = setup;
        }
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            // O botão vai sumir, e o teclado não pode sumir com ele.
            form.prompt.update(cx, |p, cx| p.focus(window, cx));
            match saved {
                Ok(()) => (form.approved, form.error) = (Some(digest), None),
                Err(e) => form.error = Some(format!("Não consegui salvar: {e:#}").into()),
            }
        }
        cx.notify();
    }

    /// O que vai rodar, de onde veio e onde, antes de a pessoa aprovar.
    fn render_setup_review(&self, form: &NewTaskForm, cx: &mut Context<Self>) -> gpui::Div {
        let setup = form.setup.read(cx).value();
        if setup.trim().is_empty() {
            return div();
        }
        let Some(project) = self.project(form.project) else { return div() };
        let Some(origin) = &form.origin else { return div().child(hint("Lendo o remoto…")) };
        if !self.setup_unapproved(form, cx) {
            return div().child(hint("Preparo aprovado para este texto e esta origem."));
        }
        let folder = project.path.display();
        let origin = origin.clone().unwrap_or_else(|| "sem remoto origin".into());
        let steps: Vec<_> = work::steps(&setup)
            .enumerate()
            .map(|(i, line)| {
                div()
                    .font_family(MONO)
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .child(format!("{}. {line}", i + 1))
            })
            .collect();
        let text = |t: String| div().text_size(px(12.)).line_height(px(18.)).child(t);
        div()
            .p(px(10.))
            .rounded(px(7.))
            .border_1()
            .border_color(coral().opacity(0.5))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(text("Revise antes de aprovar: isto roda com o seu usuário.".into()))
            .child(text(format!(
                "Origem: campo Preparo do projeto {} · pasta {folder} · remoto {origin}",
                project.name
            )))
            .child(text(format!("Onde roda: em cada cópia nova, dentro de {folder}/.enxame/")))
            .child(
                div()
                    .id("comandos-do-preparo")
                    .max_h(px(110.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(steps),
            )
            .child(hint(
                "A aprovação cobre este texto, não o que os scripts chamados por ele fazem.",
            ))
            .child(
                div().flex().child(
                    secondary(
                        "aprovar-preparo",
                        "Aprovar preparo",
                        cx.listener(|this, _, window, cx| this.approve_setup(window, cx)),
                    )
                    .debug_selector(|| "aprovar-preparo".into()),
                ),
            )
    }

    /// Lê de novo o commit e o que ficaria fora da cópia. Não mexe no que a pessoa escolheu.
    pub(super) fn load_base(&mut self, cx: &mut Context<Self>) {
        // Um número só do pedido: outra janela aberta depois não recebe esta resposta.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let Some(project) = self.new_task_form().map(|f| f.project) else { return };
        let Some(path) = self.project(project).map(|p| p.path.clone()) else { return };
        let ask = NEXT.fetch_add(1, Ordering::Relaxed);
        if let Some(form) = self.new_task_form() {
            form.base = Base::Loading;
            form.base_ask = ask;
        }
        let work = cx.background_spawn(async move { git::preview(&path) });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            this.update(cx, |this, cx| {
                let Some(form) = this.new_task_form().filter(|f| f.base_ask == ask) else { return };
                form.base = match found {
                    Ok(Some(preview)) => Base::Ready(preview),
                    Ok(None) => Base::Failed("o projeto não tem commits".into()),
                    Err(e) => Base::Failed(format!("{e:#}").into()),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn open_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("~/projetos/minha-loja"));
        let sub = cx.subscribe_in(&path, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit(window, cx);
            }
        });
        let form = ProjectForm { path: path.clone(), error: None, _sub: sub };
        self.open_modal(Modal::AddProject(form), window, cx);
        path.update(cx, |p, cx| p.focus(window, cx));
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Abrir projeto".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = answer.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.first() {
                        this.finish_add_project(path.clone(), window, cx);
                    }
                }
                Ok(Ok(None)) => {}
                _ => {
                    if let Some(Modal::AddProject(form)) = &mut this.modal {
                        form.error = Some(
                            "O seletor de pastas do sistema não abriu. Digite o caminho.".into(),
                        );
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn finish_add_project(
        &mut self,
        path: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.add_project(&path) {
            Ok(id) => self.open_new_task(Some(id), window, cx),
            Err(e) => {
                if let Some(Modal::AddProject(form)) = &mut self.modal {
                    form.error = Some(format!("{e:#}").into());
                }
                cx.notify();
            }
        }
    }

    pub fn ask_remove_task(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.any_task(id).cloned() else { return };
        let lost = if task.branch.is_some() { None } else { Some(git::Loss::default()) };
        self.open_modal(Modal::RemoveTask { id, lost, busy: false }, window, cx);
        if task.branch.is_none() {
            return;
        }
        let dirs = self.task_dirs(id);
        let work = cx.background_spawn(async move {
            let mut lost = git::Loss::default();
            for dir in dirs.iter().filter(|d| d.exists()) {
                lost.add(git::loss(dir)?);
            }
            anyhow::Ok(lost)
        });
        cx.spawn_in(window, async move |this, cx| {
            let count = work.await;
            this.update_in(cx, |this, window, cx| {
                let Some(Modal::RemoveTask { id: open, lost, .. }) = &mut this.modal else {
                    return;
                };
                if *open != id {
                    return;
                }
                match count {
                    Ok(found) => *lost = Some(found),
                    // Sem saber o que se perderia, não oferece apagar.
                    Err(e) => {
                        this.close_modal(window, cx);
                        this.say(format!("Não consegui verificar o worktree: {e:#}"), true, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Enter numa confirmação. Apagar algo que só existe no worktree exige o botão.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.modal {
            Some(Modal::RemoveTask { id, lost: Some(lost), busy }) if lost.is_empty() => {
                let id = *id;
                if !std::mem::replace(busy, true) {
                    self.remove_task(id, false, window, cx);
                }
            }
            Some(Modal::ConfirmQuit { .. }) => self.shutdown(cx),
            Some(Modal::Comandos(_)) => self.confirm_commands(window, cx),
            Some(Modal::ConfirmArchive(id)) => {
                let id = *id;
                self.archive(id, window, cx)
            }
            Some(Modal::NewTask(_) | Modal::AddProject(_) | Modal::Card(_) | Modal::Columns(_)) => {
                self.submit(window, cx)
            }
            _ => {}
        }
    }

    /// Ctrl+Enter, ou Enter num campo de uma linha.
    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Modal::NewTask(form)) = self.modal.as_ref() {
            if !form.busy {
                self.kanban.starting = form.extra.card;
            }
        }
        // Sem a prévia, o mesmo botão tenta conferir outra vez.
        if matches!(&self.modal, Some(Modal::NewTask(f)) if f.base_failed()) {
            self.load_base(cx);
            return;
        }
        if self.submit_extra(window, cx) {
            return;
        }
        if matches!(&self.modal, Some(Modal::NewTask(f)) if f.ralph.is_some()) {
            self.submit_ralph(window, cx);
            return;
        }
        if matches!(&self.modal, Some(Modal::NewTask(f)) if f.flow.is_some()) {
            self.submit_flow(window, cx);
            return;
        }
        match &mut self.modal {
            Some(Modal::NewTask(form))
                if !form.busy && !form.checking && !form.waits_for_base() =>
            {
                form.busy = true;
                form.error = None;
                // O texto de um agente não pode ir parar no shell se a escolha mudou.
                let prompt = if form.harness == harness::TERMINAL {
                    String::new()
                } else {
                    form.prompt.read(cx).value().to_string()
                };
                let name = form.name.read(cx).value().to_string();
                let (project, harness) = (form.project, form.harness.clone());
                let model =
                    Some(form.model.read(cx).value().trim().to_string()).filter(|m| !m.is_empty());
                let base = form.shown_base().filter(|_| form.isolates());
                let cancel = form.cancel.clone();
                self.remember_harness(harness.clone(), cx);
                self.create_task(project, harness, model, prompt, name, base, cancel, window, cx);
                cx.notify();
            }
            Some(Modal::AddProject(form)) => {
                let text = form.path.read(cx).value().trim().to_string();
                if !text.is_empty() {
                    self.finish_add_project(harness::expand_home(&text), window, cx);
                }
            }
            _ => {}
        }
    }

    fn submit_flow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::NewTask(form)) = &self.modal else { return };
        let ready = !form.busy && !form.checking && !form.waits_for_base();
        let Some(id) = form.flow.filter(|_| ready) else { return };
        let base = form.shown_base();
        let Some(flow) = self.flows.iter().find(|f| f.id == id).map(|f| f.flow.clone()) else {
            return;
        };
        let read = |i: &Entity<InputState>| i.read(cx).value().trim().to_string();
        let request = form.prompt.read(cx).value().trim().to_string();
        let (name, project) = (read(&form.name), form.project);
        let setup = form.setup.read(cx).value().trim().to_string();
        let unapproved = self.setup_unapproved(form, cx);
        let author = (read(&form.author_name), read(&form.author_email));
        let reached = flow.analyze().lanes;
        // Quem o fluxo vai chamar e não está instalado.
        let missing = flow
            .steps
            .iter()
            .filter(|s| reached.contains_key(&s.id))
            .filter(|s| matches!(s.kind, Kind::Agent | Kind::Join))
            .find(|s| !self.is_installed(&s.harness))
            .map(|s| self.harness(&s.harness).name);
        let error = if let Some(why) = flow.refuses(&request) {
            Some(why)
        } else if !form.can_isolate {
            Some("Um fluxo precisa de um projeto com git e pelo menos um commit.".into())
        } else if unapproved {
            Some("Revise e aprove o preparo antes de começar, ou apague o campo.".into())
        } else if let Some(name) = missing {
            Some(format!("{name} não está instalado, e este fluxo usa ele."))
        } else if let Some(why) = flow.rival_loop(|id| self.harness(id)) {
            Some(why)
        } else if form.needs_author && (author.0.is_empty() || !author.1.contains('@')) {
            Some("Diga o nome e o e-mail que assinam os commits.".into())
        } else {
            None
        };
        let (needs_author, cancel) = (form.needs_author, form.cancel.clone());
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            form.busy = error.is_none();
            form.error = error.clone().map(Into::into);
        }
        cx.notify();
        let Some(base) = base.filter(|_| error.is_none()) else { return };
        if let Err(e) = self.store.set_setup(project, &setup) {
            self.new_task_failed(format!("Não consegui salvar: {e:#}"), cx);
            return;
        }
        if let Some(p) = self.projects.iter_mut().find(|p| p.id == project) {
            p.setup = setup;
        }
        let author = needs_author.then_some(author);
        self.create_flow_task(project, id, request, name, author, base, cancel, window, cx);
    }

    pub fn render_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (width, top, body) = match self.modal.as_ref()? {
            Modal::NewTask(form) => (560., 96., self.render_new_task(form, cx)),
            Modal::Record(text) => (
                640.,
                72.,
                div()
                    .p(px(24.))
                    .child(heading("Registro do Ralph"))
                    .child(div().mt(px(12.)).whitespace_normal().child(text.clone()))
                    .into_any_element(),
            ),
            Modal::AddProject(form) => (480., 160., self.render_add_project(form, cx)),
            Modal::RemoveTask { id, lost, busy } => {
                (440., 200., self.render_remove_task(*id, lost.as_ref(), *busy, cx))
            }
            Modal::ConfirmQuit { working, .. } => (420., 200., self.render_quit(*working, cx)),
            Modal::RemoveFlow(id) => (420., 200., self.render_remove_flow(*id, cx)),
            Modal::Palette(p) => (560., 96., self.render_palette(p, cx)),
            Modal::Prompts(list) => (560., 96., self.render_prompts(list, cx)),
            Modal::Comandos(p) => (560., 96., self.render_commands(p, cx)),
            Modal::ConfirmArchive(id) => (440., 200., self.render_archive_confirm(*id, cx)),
            Modal::Card(form) => (520., 72., self.render_card_form(form, cx)),
            Modal::CardIssues(picker) => {
                (560., 96., self.render_issues(self.kanban.project, false, picker, cx))
            }
            Modal::Columns(form) => (460., 120., self.render_columns(form, cx)),
        };
        Some(
            div()
                .key_context("Modal")
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::rgba(0x000000a6))
                .flex()
                .justify_center()
                .items_start()
                .pt(px(top))
                .pb(px(24.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                )
                // Num formulário, Tab anda entre os campos também a partir do texto longo.
                .capture_action(|_: &IndentInline, window, cx| {
                    window.focus_next(cx);
                    cx.stop_propagation();
                })
                .capture_action(|_: &OutdentInline, window, cx| {
                    window.focus_prev(cx);
                    cx.stop_propagation();
                })
                // Enter confirma, a não ser que um botão esteja em foco ou algo se perca.
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    let plain = e.keystroke.key == "enter" && !e.keystroke.modifiers.modified();
                    if plain && !e.is_held && this.modal_focus.is_focused(window) {
                        this.confirm(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .id("janela")
                        .relative()
                        .w(px(width))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(line_strong())
                        .bg(raised())
                        .shadow_xl()
                        // Em janela baixa o conteúdo rola em vez de esconder os botões.
                        .max_h(gpui::relative(1.))
                        .overflow_y_scroll()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(body)
                        .with_spring("chegada", motion::arrive(true), |d, t| {
                            d.top(px(-8. * (1. - t))).opacity(t.clamp(0., 1.))
                        }),
                )
                .focus_trap("fundo", &self.modal_focus)
                .into_any_element(),
        )
    }

    fn render_new_task(&self, form: &NewTaskForm, cx: &mut Context<Self>) -> AnyElement {
        if form.ralph.is_some() {
            return self.render_quick_ralph(form, cx);
        }
        if let Some(picker) = &form.extra.issues {
            return self.render_issues(form.project, true, picker, cx);
        }
        if let Some(list) = &form.extra.list {
            return self.render_prompts(list, cx);
        }
        let compare = form.extra.compare && !form.flow.is_some();
        let many = form.extra.count() > 1;
        let plain = harness::terminal();
        let on_plain = form.harness == plain.id;
        let on_flow = form.flow.is_some();
        // Só o que dá para usar; os outros ficam na página Agentes.
        let mut harnesses = std::iter::once(&plain)
            .filter(|_| !compare)
            .chain(&self.harnesses)
            .filter(|h| h.id == form.harness || self.is_installed(&h.id))
            .map(|h| {
                let id = h.id.clone();
                let on = match compare {
                    true => form.extra.agents.contains(&h.id),
                    false => h.id == form.harness && !on_flow,
                };
                chip(SharedString::from(format!("agente-{}", h.id)), on)
                    .gap(px(6.))
                    .map(|d| match compare && on {
                        true => d.child(Icon::new(IconName::Check).size(px(13.))),
                        false => d.children(task_icon(&h.id).map(|i| i.size(px(13.)))),
                    })
                    .child(h.name.clone())
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        if compare || e.modifiers().control {
                            this.toggle_agent(id.clone(), window, cx)
                        } else {
                            this.choose_harness(id.clone(), window, cx)
                        }
                    }))
            })
            .collect::<Vec<_>>();
        if self.harnesses.iter().filter(|h| self.is_installed(&h.id)).count() > 1 {
            harnesses.push(
                chip("comparar-agentes", false)
                    .gap(px(6.))
                    .text_color(if compare { text() } else { faint() })
                    .child(Icon::new(Lucide::Columns3).size(px(13.)))
                    .child(if compare { "Um só" } else { "Comparar agentes" })
                    .tooltip(tip(if compare {
                        "Voltar a escolher um agente"
                    } else {
                        "O mesmo pedido em vários agentes (ou Ctrl clique)"
                    }))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_compare(window, cx))),
            );
        }
        let flows: Vec<_> = self
            .flows
            .iter()
            .map(|f| {
                let id = f.id;
                chip(("usar-fluxo", id as u64), form.flow == Some(id))
                    .child(f.flow.name.clone())
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.choose_flow(id, window, cx)),
                    )
            })
            .collect();
        let projects = self
            .projects
            .iter()
            .map(|p| {
                let id = p.id;
                chip(("projeto", id as u64), id == form.project).child(p.name.clone()).on_click(
                    cx.listener(move |this, _, window, cx| this.choose_project(id, window, cx)),
                )
            })
            .collect::<Vec<_>>();
        let takes_model = self.harness(&form.harness).takes_model();
        let current = form.model.read(cx).value().trim().to_string();
        let models = std::iter::once(String::new())
            .chain(form.models.iter().cloned())
            .map(|m| {
                let label = if m.is_empty() { "Padrão".to_string() } else { m.clone() };
                chip(SharedString::from(format!("modelo-{m}")), m == current).child(label).on_click(
                    cx.listener(move |this, _, window, cx| {
                        if let Some(Modal::NewTask(f)) = &this.modal {
                            f.model.update(cx, |i, cx| i.set_value(m.clone(), window, cx));
                            cx.notify();
                        }
                    }),
                )
            })
            .collect::<Vec<_>>();
        let isolated = (form.worktree || many) && form.can_isolate;
        let isolation = if many {
            compare_note(form)
        } else if !form.can_isolate {
            "Este projeto não tem commits no git, então abre direto na pasta."
        } else if form.worktree {
            "Abre numa cópia com branch própria. Sua pasta não muda."
        } else {
            "Abre na própria pasta do projeto."
        };

        div()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading("Novo terminal"))
                    .child(
                        quiet(
                            "de-uma-issue",
                            "De uma issue",
                            cx.listener(|this, _, window, cx| this.open_issues(window, cx)),
                        )
                        .h(px(28.))
                        .child(Icon::new(Lucide::CircleDot).size(px(14.)))
                        .flex_row_reverse()
                        .tooltip(tip("Começar de uma issue (Ctrl Shift I)")),
                    ),
            )
            .child(line_of(
                "Abrir",
                "",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(options(harnesses))
                    .when(many, |d| d.child(hint("Cada agente consome a própria assinatura."))),
            ))
            .when(!flows.is_empty(), |d| d.child(line_of("Fluxo", "", options(flows))))
            .when(takes_model && !on_flow && !many, |d| {
                d.child(line_of(
                    "Modelo",
                    "",
                    options(models).child(div().w(px(118.)).child(Input::new(&form.model))),
                ))
            })
            .when(self.projects.len() > 1, |d| d.child(line_of("Projeto", "", options(projects))))
            .child(line_of("Nome", "", Input::new(&form.name)))
            .when_some(form.extra.branch.as_ref().filter(|_| !on_flow && isolated), |d, branch| {
                d.child(line_of(
                    "Branch",
                    "",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .font_family(MONO)
                                .text_size(px(12.))
                                .text_color(faint())
                                .child("enxame/"),
                        )
                        .child(div().flex_1().min_w_0().child(Input::new(branch)))
                        .when(many, |d| {
                            d.child(
                                div()
                                    .font_family(MONO)
                                    .text_size(px(12.))
                                    .text_color(faint())
                                    .child("-agente"),
                            )
                        }),
                ))
            })
            .when(!on_plain || on_flow, |d| {
                let (label, note) = match (on_flow, many) {
                    (true, _) => ("Tarefa", ""),
                    (_, true) => ("Pedido", "obrigatório"),
                    _ => ("Pedido", "opcional"),
                };
                d.child(line_of(
                    label,
                    note,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(Textarea::new(&form.prompt).h(px(76.)))
                        .child(self.render_prompt_row(form, cx)),
                ))
            })
            .when(on_flow, |d| {
                d.child(line_of(
                    "Preparo",
                    "opcional",
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(Textarea::new(&form.setup).h(px(58.)))
                        .child(hint(
                            "Um comando por linha, em cada worktree que o fluxo cria. Cada linha \
                             roda no seu shell: cd e variáveis não passam para a seguinte. \
                             $PROJETO é a pasta original.",
                        ))
                        .child(self.render_setup_review(form, cx)),
                ))
                .when(form.needs_author, |d| {
                    d.child(line_of(
                        "Commits",
                        "",
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(div().flex_1().child(Input::new(&form.author_name)))
                                    .child(div().flex_1().child(Input::new(&form.author_email))),
                            )
                            .child(hint("Quem assina os commits neste projeto.")),
                    ))
                })
            })
            .when(!on_flow, |d| {
                d.child(
                    line_of(
                        "Worktree",
                        "",
                        div()
                            .min_h(px(FIELD))
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.))
                                    .text_color(muted())
                                    .child(isolation),
                            )
                            // Só mostra o estado; quem recebe o clique é a linha.
                            .when(!many, |d| {
                                d.child(
                                    Switch::new("isolar-estado").checked(isolated).tab_stop(false),
                                )
                            }),
                    )
                    .id("isolar")
                    .rounded(px(7.))
                    .when(form.can_isolate && !many, |d| {
                        d.cursor_pointer().tab_index(0).focus_visible(ring).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(Modal::NewTask(f)) = &mut this.modal {
                                    f.worktree = !f.worktree;
                                    if f.worktree {
                                        this.load_base(cx);
                                    }
                                    cx.notify();
                                }
                            },
                        ))
                    }),
                )
            })
            .when(form.isolates(), |d| d.child(line_of("Base", "", render_base(form))))
            .children(form.error.clone().map(error_line))
            .child(
                footer()
                    .justify_end()
                    .child(quiet(
                        "cancelar",
                        "Cancelar",
                        cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                    ))
                    .child(
                        primary(
                            "criar",
                            match (form.busy, on_flow) {
                                (true, _) => SharedString::from("Abrindo…"),
                                _ if form.checking => "Conferindo…".into(),
                                _ if form.waits_for_base() => match form.base {
                                    Base::Failed(_) => "Conferir de novo".into(),
                                    _ => "Conferindo…".into(),
                                },
                                (_, true) => "Começar fluxo".into(),
                                _ if many => {
                                    format!("Abrir {} terminais", form.extra.count()).into()
                                }
                                _ => "Abrir terminal".into(),
                            },
                            cx.listener(|this, _, window, cx| this.submit(window, cx)),
                        )
                        .tooltip(tip("Abrir (Ctrl Enter)"))
                        .when(
                            form.busy
                                || form.checking
                                || form.isolates() && matches!(form.base, Base::Loading),
                            |d| d.opacity(0.6),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_add_project(&self, form: &ProjectForm, cx: &mut Context<Self>) -> AnyElement {
        div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(heading("Abrir projeto"))
            .child(
                div().flex().flex_col().gap(px(6.)).child(field_label("Pasta do projeto")).child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().child(Input::new(&form.path)))
                        .child(secondary(
                            "procurar",
                            "Procurar…",
                            cx.listener(|this, _, window, cx| this.browse(window, cx)),
                        )),
                ),
            )
            .children(form.error.clone().map(error_line))
            .child(
                footer()
                    .justify_end()
                    .child(quiet(
                        "cancelar",
                        "Cancelar",
                        cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                    ))
                    .child(primary(
                        "abrir",
                        "Abrir projeto",
                        cx.listener(|this, _, window, cx| this.submit(window, cx)),
                    )),
            )
            .into_any_element()
    }

    fn render_remove_task(
        &self,
        id: i64,
        lost: Option<&git::Loss>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let task = self.any_task(id);
        let title = task.map(|t| t.title.clone()).unwrap_or_default();
        let branch = task.and_then(|t| t.branch.clone());
        let text: SharedString = match (&branch, lost) {
            (None, _) => "Ele sai da lista. A pasta do projeto não é alterada.".into(),
            (Some(_), None) => "Verificando o que se perderia…".into(),
            (Some(b), Some(lost)) => removal_text(b, lost).into(),
        };
        let dirty = lost.is_some_and(git::Loss::is_work);
        let label = if dirty { "Apagar mesmo assim" } else { "Remover terminal" };
        let go = cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window, cx| {
            if let Some(Modal::RemoveTask { busy, .. }) = &mut this.modal {
                if !std::mem::replace(busy, true) {
                    this.remove_task(id, dirty, window, cx);
                }
            }
        });
        div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(heading(format!("Remover “{title}”?")))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(if dirty { coral() } else { muted() })
                    .child(text),
            )
            .child(
                footer()
                    .justify_end()
                    .child(quiet(
                        "cancelar",
                        "Cancelar",
                        cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                    ))
                    .when(lost.is_some(), |d| {
                        d.child(danger("remover", label, go).when(busy, |d| d.opacity(0.6)))
                    }),
            )
            .into_any_element()
    }

    fn render_remove_flow(&self, id: i64, cx: &mut Context<Self>) -> AnyElement {
        let name = self.flows.iter().find(|f| f.id == id).map(|f| f.flow.name.clone());
        div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(heading(format!("Remover o fluxo “{}”?", name.unwrap_or_default())))
            .child(div().text_size(px(13.)).line_height(px(20.)).text_color(muted()).child(
                "O desenho é apagado e não dá para desfazer. O que já está rodando com ele continua.",
            ))
            .child(
                footer()
                    .justify_end()
                    .child(secondary(
                        "cancelar",
                        "Cancelar",
                        cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                    ))
                    .child(danger(
                        "remover",
                        "Remover fluxo",
                        cx.listener(move |this, _, window, cx| this.remove_flow(id, window, cx)),
                    )),
            )
            .into_any_element()
    }

    fn render_quit(&self, working: usize, cx: &mut Context<Self>) -> AnyElement {
        let text = if working == 1 {
            "1 terminal está trabalhando e será interrompido.".to_string()
        } else {
            format!("{working} terminais estão trabalhando e serão interrompidos.")
        };
        div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(heading("Sair do Enxame?"))
            .child(
                div().text_size(px(13.)).line_height(px(20.)).text_color(muted()).child(format!(
                    "{text} Eles continuam na lista, e dá para retomar a conversa dos agentes depois."
                )),
            )
            .child(
                footer()
                    .justify_end()
                    .child(quiet(
                        "cancelar",
                        "Continuar aqui",
                        cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                    ))
                    .child(danger("sair", "Sair", cx.listener(|this, _, _, cx| this.shutdown(cx)))),
            )
            .into_any_element()
    }
}

const FIELD: f32 = 30.;

/// Uma linha do formulário: o rótulo numa coluna estreita, o campo ao lado.
fn line_of(label: &'static str, note: &'static str, field: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .gap(px(16.))
        .child(
            div()
                .flex_none()
                .w(px(68.))
                .pt(px(4.))
                .child(field_label(label))
                .when(!note.is_empty(), |d| {
                    d.child(div().text_size(px(11.5)).text_color(faint()).child(note))
                }),
        )
        .child(div().flex_1().min_w_0().child(field))
}

fn options(items: Vec<gpui::Stateful<gpui::Div>>) -> gpui::Div {
    div().flex().flex_wrap().items_center().gap(px(4.)).children(items)
}

fn hint(text: &'static str) -> gpui::Div {
    div().text_size(px(12.)).line_height(px(18.)).text_color(faint()).child(text)
}

fn heading(text: impl Into<SharedString>) -> gpui::Div {
    div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(text.into())
}

fn footer() -> gpui::Div {
    div().pt(px(4.)).flex().items_center().gap(px(8.))
}

fn error_line(text: SharedString) -> gpui::Div {
    div().text_size(px(13.)).line_height(px(19.)).text_color(coral()).child(text)
}

/// O commit de onde a cópia parte e o que não vai com ela.
fn render_base(form: &NewTaskForm) -> gpui::Div {
    let preview = match &form.base {
        Base::Ready(preview) if !form.checking => preview,
        Base::Failed(why) if !form.checking => {
            return error_line(format!("Não consegui conferir a base: {why}").into())
        }
        _ => return hint("Conferindo o commit e a pasta…").pt(px(6.)),
    };
    let place = preview.branch.clone().unwrap_or_else(|| "HEAD solto".into());
    let left_out = left_out(preview);
    div()
        .pt(px(5.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.))
                .child(
                    div()
                        .flex_none()
                        .font_family(MONO)
                        .text_size(px(12.))
                        .child(preview.base.chars().take(8).collect::<String>()),
                )
                .child(div().flex_1().min_w_0().truncate().child(preview.subject.clone()))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(160.))
                        .truncate()
                        .font_family(MONO)
                        .text_size(px(12.))
                        .text_color(faint())
                        .child(place),
                ),
        )
        .child(hint(if left_out.is_empty() {
            "A pasta está igual a este commit."
        } else {
            "A cópia parte deste commit. Não vão com ela:"
        }))
        .children(left_out.into_iter().map(|line| {
            div().text_size(px(12.)).line_height(px(18.)).text_color(muted()).child(line)
        }))
}

/// Uma linha por grupo do que fica na pasta original; só nomes.
fn left_out(preview: &git::Preview) -> Vec<String> {
    let groups = [
        (&preview.changed, "mudança sem commit", "mudanças sem commit"),
        (&preview.new, "arquivo novo", "arquivos novos"),
        (&preview.ignored, "ignorado pelo git", "ignorados pelo git"),
    ];
    let filled = groups.into_iter().filter(|(names, ..)| !names.is_empty());
    filled
        .map(|(names, one, many)| {
            let label = if names.len() == 1 { one } else { many };
            format!("{} {label}: {}", names.len(), some_names(names, 8))
        })
        .collect()
}

/// Os primeiros nomes e quantos faltam.
fn some_names(names: &[String], most: usize) -> String {
    let shown = names.iter().take(most).cloned().collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(most) {
        0 => shown,
        n => format!("{shown} e mais {n}"),
    }
}

fn removal_text(branch: &str, lost: &git::Loss) -> String {
    let mut gone = vec![];
    match lost.files {
        0 => {}
        1 => gone.push("1 arquivo não commitado".to_string()),
        n => gone.push(format!("{n} arquivos não commitados")),
    }
    match lost.commits {
        0 => {}
        1 => gone.push("1 commit fora de qualquer branch".to_string()),
        n => gone.push(format!("{n} commits fora de qualquer branch")),
    }
    let mut text = if gone.is_empty() {
        "A pasta do worktree será apagada.".to_string()
    } else {
        format!("Isto se perde para sempre: {}.", gone.join(" e "))
    };
    if !lost.ignored.is_empty() {
        let shown = some_names(&lost.ignored, 4);
        text += &format!(" Os arquivos ignorados pelo git também são apagados: {shown}.");
    }
    text + &format!(" A branch {branch} continua no projeto.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_stays_out_is_grouped_and_cut() {
        let names = |n: usize| (1..=n).map(|i| format!("a {i}")).collect::<Vec<_>>();
        let mut preview = git::Preview::default();
        assert!(left_out(&preview).is_empty());
        preview.changed = names(1);
        preview.new = names(10);
        preview.ignored = vec![".env".into(), "node_modules/".into()];
        assert_eq!(
            left_out(&preview),
            [
                "1 mudança sem commit: a 1",
                "10 arquivos novos: a 1, a 2, a 3, a 4, a 5, a 6, a 7, a 8 e mais 2",
                "2 ignorados pelo git: .env, node_modules/",
            ]
        );
    }
}
