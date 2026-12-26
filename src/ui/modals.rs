//! Janelas sobrepostas: nova tarefa, abrir projeto e confirmações.

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, MouseButton, PathPromptOptions,
    SharedString, Subscription, Window,
};
use gpui_component::{
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    switch::Switch,
};

use super::{palette::Palette, theme::*, widgets::*, workspace::*};
use crate::{git, harness};

pub enum Modal {
    NewTask(NewTaskForm),
    AddProject(ProjectForm),
    /// `lost` é `None` enquanto conta os arquivos não commitados.
    RemoveTask { id: i64, lost: Option<usize>, busy: bool },
    ConfirmQuit { working: usize },
    Palette(Palette),
}

pub struct NewTaskForm {
    pub prompt: Entity<TextareaState>,
    pub name: Entity<InputState>,
    pub project: i64,
    pub harness: String,
    pub worktree: bool,
    /// Sem repositório com commits não há de onde tirar um worktree.
    pub can_isolate: bool,
    pub busy: bool,
    pub error: Option<SharedString>,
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
        if self.modal.take().is_some() {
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
        // Repete o último agente usado; senão, o primeiro instalado.
        let harness = self
            .tasks
            .last()
            .map(|t| t.harness.clone())
            .filter(|h| self.is_installed(h))
            .or_else(|| {
                self.harnesses.iter().find(|h| self.is_installed(&h.id)).map(|h| h.id.clone())
            })
            .unwrap_or_else(|| "claude".into());
        let form = NewTaskForm {
            prompt: prompt.clone(),
            name,
            project,
            harness,
            worktree: true,
            can_isolate: true,
            busy: false,
            error: None,
        };
        self.open_modal(Modal::NewTask(form), window, cx);
        self.choose_project(project, cx);
        prompt.update(cx, |p, cx| p.focus(window, cx));
    }

    fn choose_project(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(path) = self.project(id).map(|p| p.path.clone()) else { return };
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            form.project = id;
        }
        let work = cx.background_spawn(async move { git::head_commit(&path).is_ok() });
        cx.spawn(async move |this, cx| {
            let ok = work.await;
            this.update(cx, |this, cx| {
                if let Some(Modal::NewTask(form)) = &mut this.modal {
                    if form.project == id {
                        form.can_isolate = ok;
                        form.worktree = ok;
                        cx.notify();
                    }
                }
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
        let Some(task) = self.task(id).cloned() else { return };
        let lost = if task.branch.is_some() { None } else { Some(0) };
        self.open_modal(Modal::RemoveTask { id, lost, busy: false }, window, cx);
        if task.branch.is_none() {
            return;
        }
        let work = cx.background_spawn(async move {
            if task.dir.exists() { git::uncommitted_count(&task.dir) } else { Ok(0) }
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
                    Ok(n) => *lost = Some(n),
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

    /// Ctrl+Enter, ou Enter num campo de uma linha.
    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.modal {
            Some(Modal::NewTask(form)) if !form.busy => {
                form.busy = true;
                form.error = None;
                let prompt = form.prompt.read(cx).value().to_string();
                let name = form.name.read(cx).value().to_string();
                let (project, harness) = (form.project, form.harness.clone());
                let isolate = form.worktree && form.can_isolate;
                self.create_task(project, harness, prompt, name, isolate, window, cx);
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

    pub fn render_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (width, top, body) = match self.modal.as_ref()? {
            Modal::NewTask(form) => (580., 96., self.render_new_task(form, cx)),
            Modal::AddProject(form) => (480., 160., self.render_add_project(form, cx)),
            Modal::RemoveTask { id, lost, busy } => {
                (440., 200., self.render_remove_task(*id, *lost, *busy, cx))
            }
            Modal::ConfirmQuit { working } => (420., 200., self.render_quit(*working, cx)),
            Modal::Palette(p) => (560., 96., self.render_palette(p, cx)),
        };
        Some(
            div()
                .id("fundo")
                .key_context("Modal")
                .track_focus(&self.modal_focus)
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::rgba(0x0a0a0999))
                .flex()
                .justify_center()
                .items_start()
                .pt(px(top))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                )
                .child(
                    div()
                        .id("janela")
                        .w(px(width))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(line_strong())
                        .bg(side())
                        .shadow_xl()
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(body),
                )
                .into_any_element(),
        )
    }

    fn render_new_task(&self, form: &NewTaskForm, cx: &mut Context<Self>) -> AnyElement {
        let harnesses = self.harnesses.iter().map(|h| {
            let (on, installed) = (h.id == form.harness, self.is_installed(&h.id));
            let id = h.id.clone();
            div()
                .id(SharedString::from(format!("agente-{}", h.id)))
                .h(px(34.))
                .pl(px(6.))
                .pr(px(11.))
                .rounded(px(7.))
                .border_1()
                .border_color(if on { honey() } else { line() })
                .when(on, |d| d.bg(selected()))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.))
                .child(harness_tile(h, 20.))
                .child(h.name.clone())
                .map(|d| {
                    if installed {
                        d.cursor_pointer().hover(|s| s.bg(hover())).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(Modal::NewTask(f)) = &mut this.modal {
                                    f.harness = id.clone();
                                    cx.notify();
                                }
                            },
                        ))
                    } else {
                        d.opacity(0.42)
                    }
                })
        });
        let missing = self.harnesses.iter().any(|h| !self.is_installed(&h.id));
        let projects = self.projects.iter().map(|p| {
            let (id, on) = (p.id, p.id == form.project);
            div()
                .id(("projeto", id as u64))
                .h(px(30.))
                .px(px(11.))
                .rounded(px(7.))
                .border_1()
                .border_color(if on { honey() } else { line() })
                .when(on, |d| d.bg(selected()))
                .flex()
                .items_center()
                .text_size(px(13.))
                .cursor_pointer()
                .hover(|s| s.bg(hover()))
                .child(p.name.clone())
                .on_click(cx.listener(move |this, _, _, cx| this.choose_project(id, cx)))
        });
        let isolation = if !form.can_isolate {
            "Este projeto não tem commits no git, então o agente trabalha direto na pasta."
        } else if form.worktree {
            "O agente trabalha numa cópia com branch própria. Sua pasta não muda."
        } else {
            "O agente altera a pasta do projeto diretamente."
        };

        div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(heading("Nova tarefa"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field_label("O que o agente deve fazer"))
                    .child(Textarea::new(&form.prompt).h(px(104.))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(field_label("Agente"))
                    .child(div().flex().flex_wrap().gap(px(6.)).children(harnesses))
                    .when(missing, |d| {
                        d.child(
                            div()
                                .text_size(px(12.))
                                .text_color(faint())
                                .child("Os apagados não estão instalados nesta máquina."),
                        )
                    }),
            )
            .when(self.projects.len() > 1, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(field_label("Projeto"))
                        .child(div().flex().flex_wrap().gap(px(6.)).children(projects)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field_label("Nome da tarefa"))
                    .child(Input::new(&form.name)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(13.)).child("Worktree próprio"))
                            .child(
                                div().text_size(px(12.)).text_color(faint()).child(isolation),
                            ),
                    )
                    .child(
                        Switch::new("isolar")
                            .checked(form.worktree && form.can_isolate)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                if let Some(Modal::NewTask(f)) = &mut this.modal {
                                    f.worktree = *on;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .children(form.error.clone().map(error_line))
            .child(
                footer()
                    .child(keycap("Ctrl Enter"))
                    .child(div().flex_1())
                    .child(secondary(
                        "cancelar",
                        "Cancelar",
                        cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                    ))
                    .child(
                        primary(
                            "criar",
                            if form.busy { "Criando…" } else { "Criar tarefa" },
                            cx.listener(|this, _, window, cx| this.submit(window, cx)),
                        )
                        .when(form.busy, |d| d.opacity(0.6)),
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
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field_label("Pasta do projeto"))
                    .child(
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
                    .child(secondary(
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
        lost: Option<usize>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let task = self.task(id);
        let title = task.map(|t| t.title.clone()).unwrap_or_default();
        let branch = task.and_then(|t| t.branch.clone());
        let text: SharedString = match (&branch, lost) {
            (None, _) => "Ela sai da lista. A pasta do projeto não é alterada.".into(),
            (Some(_), None) => "Verificando se há algo não commitado…".into(),
            (Some(b), Some(0)) => {
                format!("A pasta do worktree será apagada. Os commits continuam na branch {b}.")
                    .into()
            }
            (Some(b), Some(n)) => {
                let files = if n == 1 {
                    "1 arquivo não commitado será perdido".to_string()
                } else {
                    format!("{n} arquivos não commitados serão perdidos")
                };
                format!("{files} para sempre. Só o que já foi commitado continua, na branch {b}.")
                    .into()
            }
        };
        let dirty = lost.unwrap_or(0) > 0;
        let label = if dirty { "Apagar mesmo assim" } else { "Remover tarefa" };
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
                    .child(secondary(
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

    fn render_quit(&self, working: usize, cx: &mut Context<Self>) -> AnyElement {
        let text = if working == 1 {
            "1 agente está trabalhando e será interrompido.".to_string()
        } else {
            format!("{working} agentes estão trabalhando e serão interrompidos.")
        };
        div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(heading("Sair do Enxame?"))
            .child(
                div().text_size(px(13.)).line_height(px(20.)).text_color(muted()).child(format!(
                    "{text} As tarefas ficam salvas e dá para retomar a conversa depois."
                )),
            )
            .child(
                footer()
                    .justify_end()
                    .child(secondary(
                        "cancelar",
                        "Continuar aqui",
                        cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                    ))
                    .child(danger("sair", "Sair", cx.listener(|this, _, _, cx| this.shutdown(cx)))),
            )
            .into_any_element()
    }
}

fn heading(text: impl Into<SharedString>) -> gpui::Div {
    div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(text.into())
}

fn footer() -> gpui::Div {
    div().pt(px(4.)).flex().items_center().gap(px(8.))
}

fn error_line(text: SharedString) -> gpui::Div {
    div().text_size(px(13.)).line_height(px(19.)).text_color(coral()).child(text)
}
