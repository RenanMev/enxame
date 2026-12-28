//! O mesmo pedido em vários agentes: escolher, criar as tentativas e comparar.

use std::{collections::HashMap, rc::Rc};

use anyhow::Result;
use gpui::{
    actions, div, prelude::*, px, uniform_list, AnyElement, ClickEvent, Context, Entity,
    FontWeight, ScrollHandle, SharedString, Stateful, UniformListScrollHandle, Window,
};
use gpui_component::{input::InputState, scroll::ScrollableElement as _, IconName};
use gpui_kit_assets::IconName as Lucide;

use super::{
    diff::diff_line,
    issues::IssuePicker,
    modals::{Modal, NewTaskForm},
    prompts::{Naming, PromptList},
    theme::*,
    widgets::*,
    workspace::*,
};
use crate::{
    git::{self, DiffLine, FileChange},
    harness::{self, Start},
    store::{Groups, SavedPrompt, Task},
};

actions!(enxame, [CompareGroup]);

/// O que o "Novo terminal" aceita além de um agente num projeto.
#[derive(Default)]
pub struct Extra {
    /// Seleção múltipla ligada.
    pub compare: bool,
    pub agents: Vec<String>,
    /// Só aparece quando há um nome de branch sugerido (issue).
    pub branch: Option<Entity<InputState>>,
    pub issues: Option<IssuePicker>,
    pub list: Option<PromptList>,
    pub naming: Option<Naming>,
    /// A tarefa do quadro, com o projeto dela, que este terminal vai levar.
    pub card: Option<(i64, i64)>,
}

impl Extra {
    /// Quantos agentes vão abrir.
    pub fn count(&self) -> usize {
        if self.compare {
            self.agents.len().max(1)
        } else {
            1
        }
    }
}

/// Comparações abertas e pedidos salvos.
#[derive(Default)]
pub struct Launcher {
    pub groups: Groups,
    pub prompts: Vec<SavedPrompt>,
    pub compare: Comparison,
}

#[derive(Default)]
pub struct Comparison {
    pub group: i64,
    columns: HashMap<i64, Column>,
    scroll: ScrollHandle,
    /// Tentativas cuja remoção a pessoa pediu; uma confirmação por vez.
    queue: Vec<i64>,
}

#[derive(Default)]
struct Column {
    files: Option<Result<Vec<FileChange>, SharedString>>,
    selected: Option<String>,
    lines: Rc<Vec<DiffLine>>,
    scroll: UniformListScrollHandle,
    busy: bool,
}

/// A branch de cada tentativa: o nome do agente sempre sobrevive ao corte do `slug`.
pub fn group_branch(base: &str, agent: &str) -> String {
    let room = 36usize.saturating_sub(agent.chars().count() + 1).max(8);
    let base: String = git::slug(base).chars().take(room).collect();
    format!("{} {agent}", base.trim_end_matches('-'))
}

/// O agente vem na frente: a barra lateral corta o fim do nome.
fn attempt_title(agent: &str, base: &str) -> String {
    format!("{agent} · {base}").chars().take(80).collect()
}

struct Attempt {
    harness: String,
    name: String,
    title: String,
    slug: String,
}

impl Workspace {
    pub fn load_groups(&mut self, cx: &mut Context<Self>) {
        match self.store.groups() {
            Ok(groups) => self.start.groups = groups,
            Err(e) => self.say(format!("Não li as comparações: {e:#}"), true, cx),
        }
    }

    /// Os terminais de um grupo, na ordem em que nasceram.
    pub fn members(&self, group: i64) -> Vec<i64> {
        let of = &self.start.groups.of;
        self.tasks.iter().filter(|t| of.get(&t.id) == Some(&group)).map(|t| t.id).collect()
    }

    /// Só quando há o que comparar.
    pub fn group_of(&self, task: i64) -> Option<i64> {
        let group = *self.start.groups.of.get(&task)?;
        (self.members(group).len() > 1).then_some(group)
    }

    // ---- no "Novo terminal" ----

    pub fn toggle_compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.harnesses.iter().find(|h| self.is_installed(&h.id)).map(|h| h.id.clone());
        let Some(Modal::NewTask(form)) = &mut self.modal else { return };
        form.error = None;
        if form.extra.compare {
            form.extra.compare = false;
            form.extra.agents.clear();
        } else {
            // O terminal puro e os fluxos não se comparam.
            let current =
                if form.harness == harness::TERMINAL { first } else { Some(form.harness.clone()) };
            let Some(current) = current else { return };
            form.extra.compare = true;
            form.extra.agents = vec![current.clone()];
            self.choose_harness(current, window, cx);
        }
        cx.notify();
    }

    /// Ctrl clique, ou clique no modo de comparar: liga e desliga o agente.
    pub fn toggle_agent(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if id == harness::TERMINAL {
            return;
        }
        if !matches!(&self.modal, Some(Modal::NewTask(f)) if f.extra.compare) {
            self.toggle_compare(window, cx);
        }
        let Some(Modal::NewTask(form)) = &mut self.modal else { return };
        let isolated = form.isolates();
        let agents = &mut form.extra.agents;
        match agents.iter().position(|a| *a == id) {
            // Sempre sobra um.
            Some(at) if agents.len() > 1 => {
                agents.remove(at);
            }
            Some(_) => return,
            None => agents.push(id),
        }
        let first = agents[0].clone();
        form.error = None;
        let flow = form.flow.take();
        let reload = !isolated && form.isolates();
        if flow.is_some() || form.harness != first {
            self.choose_harness(first, window, cx);
        }
        if reload {
            self.load_base(cx);
        }
        cx.notify();
    }

    /// Ctrl Enter nas telas de dentro, e os casos que o `create_task` não cobre:
    /// vários agentes ou nome de branch escolhido.
    pub fn submit_extra(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(self.modal, Some(Modal::Prompts(_))) {
            self.submit_list(window, cx);
            return true;
        }
        match &self.modal {
            Some(Modal::Card(_)) => self.submit_card(window, cx),
            Some(Modal::Columns(_)) => self.submit_columns(window, cx),
            Some(Modal::CardIssues(_)) => self.pick_issue(None, window, cx),
            _ => {}
        }
        let Some(Modal::NewTask(form)) = &self.modal else { return false };
        if form.extra.issues.is_some() {
            self.pick_issue(None, window, cx);
            return true;
        }
        if form.extra.list.is_some() {
            self.submit_list(window, cx);
            return true;
        }
        if form.flow.is_some() {
            return false;
        }
        let branch = form
            .extra
            .branch
            .as_ref()
            .map(|b| b.read(cx).value().trim().trim_start_matches("enxame/").to_string())
            .filter(|b| !b.is_empty());
        let many = form.extra.count() > 1;
        if !many && !(branch.is_some() && form.isolates()) {
            return false;
        }
        if form.busy || form.checking || form.waits_for_base() {
            return true;
        }
        let request = if form.harness == harness::TERMINAL {
            String::new()
        } else {
            form.prompt.read(cx).value().to_string()
        };
        let agents = if many { form.extra.agents.clone() } else { vec![form.harness.clone()] };
        let error = if many && !form.can_isolate {
            Some(
                "Comparar precisa de um projeto com git e pelo menos um commit: cada agente \
                 trabalha numa cópia própria."
                    .to_string(),
            )
        } else if many && request.trim().is_empty() {
            Some(format!("Escreva o pedido: é o que os {} agentes vão receber.", agents.len()))
        } else {
            None
        };
        let name = form.name.read(cx).value().to_string();
        let model =
            Some(form.model.read(cx).value().trim().to_string()).filter(|m| !m.is_empty() && !many);
        let (project, commit, cancel) = (form.project, form.shown_base(), form.cancel.clone());
        let base = task_title(&name, &request, &self.harness(&agents[0]).name);
        let branch = branch.unwrap_or_else(|| base.clone());
        let attempts: Vec<Attempt> = agents
            .iter()
            .map(|id| {
                let name = self.harness(id).name;
                Attempt {
                    harness: id.clone(),
                    title: if many { attempt_title(&name, &base) } else { base.clone() },
                    slug: if many { group_branch(&branch, id) } else { branch.clone() },
                    name,
                }
            })
            .collect();
        if let Some(Modal::NewTask(form)) = &mut self.modal {
            form.busy = error.is_none();
            form.error = error.clone().map(Into::into);
        }
        cx.notify();
        if let Some(commit) = commit.filter(|_| error.is_none()) {
            // Como na lista, vale o último dos agentes.
            if let Some(last) = attempts.last() {
                self.remember_harness(last.harness.clone(), cx);
            }
            self.create_attempts(project, attempts, model, request, commit, cancel, window, cx);
        }
        true
    }

    /// Um worktree e um terminal por agente; o que falhar não leva os outros junto.
    fn create_attempts(
        &mut self,
        project_id: i64,
        attempts: Vec<Attempt>,
        model: Option<String>,
        prompt: String,
        base: String,
        cancel: git::Cancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(project_id).cloned() else { return };
        let (root, asked) = (project.path.clone(), cancel.clone());
        let work = cx.background_spawn(async move {
            let slugs: Vec<_> = attempts.iter().map(|a| a.slug.clone()).collect();
            let trees = git::create_worktrees(&project.path, &slugs, &base, &asked)?;
            anyhow::Ok(attempts.into_iter().zip(trees).collect::<Vec<_>>())
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = work.await;
            this.update_in(cx, |this, window, cx| {
                if cancel.is_set() {
                    let trees: Vec<_> = made.into_iter().flatten().flat_map(|(_, t)| t).collect();
                    cx.background_spawn(async move { git::undo_worktrees(&root, &trees) }).detach();
                    return;
                }
                let made = match made {
                    Ok(made) => made,
                    Err(e) => {
                        this.creation_failed("Não consegui criar", e, cx);
                        cx.notify();
                        return;
                    }
                };
                let many = made.len() > 1;
                let (mut ids, mut failed) = (vec![], vec![]);
                for (attempt, tree) in made {
                    let saved = tree.and_then(|tree| {
                        let mut task = Task {
                            id: 0,
                            project_id,
                            title: attempt.title,
                            harness: attempt.harness,
                            model: model.clone().filter(|_| !many),
                            dir: tree.path,
                            branch: Some(tree.branch),
                            base_commit: Some(tree.base_commit),
                        };
                        this.store.add_task(&mut task)?;
                        Ok(task)
                    });
                    match saved {
                        Ok(task) => {
                            ids.push(task.id);
                            this.tasks.push(task);
                        }
                        Err(e) => failed.push(format!("{} não abriu: {e:#}", attempt.name)),
                    }
                }
                let Some(&first) = ids.first() else {
                    this.new_task_failed(failed.join("\n"), cx);
                    cx.notify();
                    return;
                };
                if many {
                    if let Err(e) = this.store.add_group(&ids) {
                        failed.push(format!("Não agrupei as tentativas: {e:#}"));
                    }
                }
                this.load_groups(cx);
                this.link_started(first, cx);
                this.close_busy_modal();
                this.select_task(first, window, cx);
                for id in ids {
                    // Selecionar o primeiro já abre um terminal puro.
                    if this.terminals.contains_key(&id) {
                        continue;
                    }
                    let model = this.task(id).and_then(|t| t.model.clone());
                    let start = Start::New { prompt: &prompt, model: model.as_deref() };
                    this.start_agent(id, start, window, cx);
                }
                if !failed.is_empty() {
                    this.say(failed.join("\n"), true, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- tela ----

    pub fn open_compare(&mut self, group: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.start.compare.group != group {
            self.start.compare = Comparison { group, ..Default::default() };
        }
        self.page = Page::Compare;
        window.focus(&self.focus, cx);
        self.refresh_compare(cx);
        cx.notify();
    }

    pub fn compare_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active.and_then(|id| self.group_of(id)) {
            Some(group) => self.open_compare(group, window, cx),
            None => self.say("Este terminal não faz parte de uma comparação.", false, cx),
        }
    }

    /// Relê as colunas; quem ainda está lendo não recomeça.
    pub fn refresh_compare(&mut self, cx: &mut Context<Self>) {
        if self.page != Page::Compare {
            return;
        }
        for id in self.members(self.start.compare.group) {
            self.refresh_column(id, cx);
        }
    }

    fn refresh_column(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(task) = self.task(id).cloned() else { return };
        let column = self.start.compare.columns.entry(id).or_default();
        if std::mem::replace(&mut column.busy, true) {
            return;
        }
        let asked = column.selected.clone();
        let wanted = asked.clone();
        let work = cx.background_spawn(async move {
            let files = read_changes(&task)?;
            let file = files.iter().find(|f| Some(&f.path) == wanted.as_ref()).or(files.first());
            let lines = match file {
                Some(f) => git::file_diff(&task.dir, &base_of(&task), f)?,
                None => vec![],
            };
            let path = file.map(|f| f.path.clone());
            anyhow::Ok((files, path, lines))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                let Some(column) = this.start.compare.columns.get_mut(&id) else { return };
                column.busy = false;
                // A pessoa trocou de arquivo no meio da leitura.
                if column.selected != asked {
                    this.refresh_column(id, cx);
                    return;
                }
                match result {
                    Ok((files, selected, lines)) => {
                        let same = column.selected == selected
                            && *column.lines == lines
                            && matches!(&column.files, Some(Ok(f)) if *f == files);
                        if same {
                            return;
                        }
                        let total =
                            files.iter().fold((0, 0), |(a, r), f| (a + f.added, r + f.removed));
                        column.files = Some(Ok(files));
                        column.selected = selected;
                        column.lines = lines.into();
                        this.totals.insert(id, total);
                    }
                    Err(e) => column.files = Some(Err(format!("{e:#}").into())),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn keep(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&group) = self.start.groups.of.get(&id) else { return };
        if let Err(e) = self.store.choose(group, id) {
            self.say(format!("Não guardei a escolha: {e:#}"), true, cx);
            return;
        }
        self.start.groups.chosen.insert(group, id);
        // O botão clicado deixa de existir.
        window.focus(&self.focus, cx);
        self.active = Some(id);
        self.changes = Changes::default();
        self.changes_job = None;
        cx.notify();
    }

    /// Passa pela confirmação de sempre, uma tentativa de cada vez.
    fn remove_others(&mut self, keep: i64, window: &mut Window, cx: &mut Context<Self>) {
        let mut others = self.members(self.start.compare.group);
        others.retain(|id| *id != keep);
        let Some(&next) = others.first() else { return };
        self.ask_remove_task(next, window, cx);
        self.start.compare.queue = others;
    }

    pub fn cancel_removals(&mut self) {
        self.start.compare.queue.clear();
    }

    /// Chamado quando um terminal sai: o número dele pode ser reaproveitado.
    pub fn after_removal(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.load_groups(cx);
        self.load_openers();
        // A tarefa do quadro que estava com ele ficou sem dono.
        self.load_boards(cx);
        self.start.compare.columns.remove(&id);
        if self.start.compare.queue.first() != Some(&id) {
            return;
        }
        self.start.compare.queue.remove(0);
        if let Some(&next) = self.start.compare.queue.first() {
            let rest = std::mem::take(&mut self.start.compare.queue);
            self.ask_remove_task(next, window, cx);
            self.start.compare.queue = rest;
        } else if self.page == Page::Compare {
            if let Some(&kept) = self.start.groups.chosen.get(&self.start.compare.group) {
                self.select_task(kept, window, cx);
            }
        }
    }

    pub fn compare_row_button(
        &self,
        id: i64,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<gpui::Div>> {
        let group = self.group_of(id)?;
        Some(icon_button(
            ("comparar-linha", id as u64),
            Lucide::Columns3,
            "Comparar tentativas",
            cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_compare(group, window, cx)
            }),
        ))
    }

    pub fn compare_top_button(&self, cx: &mut Context<Self>) -> Option<Stateful<gpui::Div>> {
        let group = self.group_of(self.active.filter(|_| self.page == Page::Task)?)?;
        Some(
            secondary(
                "comparar-topo",
                "Comparar",
                cx.listener(move |this, _, window, cx| this.open_compare(group, window, cx)),
            )
            .h(px(28.))
            .tooltip(tip("Comparar as tentativas deste pedido")),
        )
    }

    pub fn compare_title(&self, cx: &mut Context<Self>) -> AnyElement {
        super::shell::still()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon_button(
                "voltar-da-comparacao",
                IconName::ArrowLeft,
                "Voltar ao terminal",
                cx.listener(|this, _, window, cx| match this.active {
                    Some(id) => this.select_task(id, window, cx),
                    None => {
                        this.page = Page::Task;
                        cx.notify();
                    }
                }),
            ))
            .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child("Comparar"))
            .into_any_element()
    }

    pub fn render_compare(&self, cx: &mut Context<Self>) -> AnyElement {
        let members = self.members(self.start.compare.group);
        if members.is_empty() {
            return div()
                .p(px(24.))
                .text_size(px(13.))
                .text_color(muted())
                .child("As tentativas deste pedido foram removidas. Escolha um terminal ao lado.")
                .into_any_element();
        }
        let kept = self.start.groups.chosen.get(&self.start.compare.group).copied();
        let columns = members
            .iter()
            .filter_map(|id| self.task(*id))
            .map(|t| self.render_column(t, kept == Some(t.id), cx))
            .collect::<Vec<_>>();
        let others = members.len().saturating_sub(1);
        let banner = kept.and_then(|id| self.task(id)).map(|t| {
            let id = t.id;
            let name = self.harness(&t.harness).name;
            div()
                .flex_none()
                .px(px(16.))
                .py(px(8.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .border_b_1()
                .border_color(line())
                .child(
                    div()
                        .flex_1()
                        .min_w(px(180.))
                        .text_size(px(13.))
                        .child(format!("Você ficou com a tentativa do {name}.")),
                )
                .when(others > 0, |d| {
                    let label = if others == 1 {
                        "Remover a outra…".to_string()
                    } else {
                        format!("Remover as outras {others}…")
                    };
                    d.child(secondary(
                        "remover-outras",
                        label,
                        cx.listener(move |this, _, window, cx| this.remove_others(id, window, cx)),
                    ))
                })
                .child(primary(
                    "abrir-escolhida",
                    "Abrir o terminal",
                    cx.listener(move |this, _, window, cx| this.select_task(id, window, cx)),
                ))
        });
        let scroll = &self.start.compare.scroll;
        div()
            .size_full()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(line())
            .children(banner)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("colunas")
                            .size_full()
                            .flex()
                            .overflow_x_scroll()
                            .track_scroll(scroll)
                            .children(columns),
                    )
                    .horizontal_scrollbar(scroll),
            )
            .into_any_element()
    }

    fn render_column(&self, task: &Task, kept: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = task.id;
        let agent = self.harness(&task.harness).name;
        let status = self.status(id, cx);
        let column = self.start.compare.columns.get(&id);
        let files = column.and_then(|c| c.files.as_ref());
        let (added, removed) = self.totals.get(&id).copied().unwrap_or_default();
        let count = match files {
            Some(Ok(f)) if f.len() == 1 => "1 arquivo".to_string(),
            Some(Ok(f)) => format!("{} arquivos", f.len()),
            _ => String::new(),
        };
        let message = |text: SharedString, color| {
            div()
                .flex_1()
                .p(px(14.))
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        let body = match (column, files) {
            (_, None) | (None, _) => message("Lendo as alterações…".into(), muted()),
            (_, Some(Err(e))) => message(e.clone(), coral()),
            (_, Some(Ok(f))) if f.is_empty() => message("Nada mudou ainda.".into(), muted()),
            (Some(column), Some(Ok(files))) => {
                let rows = files.iter().enumerate().map(|(i, f)| {
                    let on = column.selected.as_ref() == Some(&f.path);
                    let (letter, color) = change_mark(f.kind);
                    let path = f.path.clone();
                    div()
                        .id(SharedString::from(format!("comparar-{id}-{i}")))
                        .flex_none()
                        .h(px(28.))
                        .mx(px(6.))
                        .px(px(8.))
                        .rounded(px(7.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.5))
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_visible(ring)
                        .when(on, |d| d.bg(selected()))
                        .when(!on, |d| d.hover(|s| s.bg(hover())))
                        .child(div().w(px(10.)).font_family(MONO).text_color(color).child(letter))
                        .child(div().flex_1().min_w_0().truncate().child(f.path.clone()))
                        .child(stat(f.added, f.removed))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(c) = this.start.compare.columns.get_mut(&id) {
                                c.selected = Some(path.clone());
                                c.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                            }
                            this.refresh_column(id, cx);
                            cx.notify();
                        }))
                });
                let lines = column.lines.clone();
                let widest = lines
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, l)| l.text.chars().count())
                    .map(|(i, _)| i);
                let list =
                    uniform_list(("diff-coluna", id as u64), lines.len(), move |range, _, _| {
                        range.map(|i| diff_line(&lines[i])).collect::<Vec<_>>()
                    })
                    .track_scroll(&column.scroll)
                    .with_width_from_item(widest)
                    .with_horizontal_sizing_behavior(
                        gpui::ListHorizontalSizingBehavior::Unconstrained,
                    )
                    .size_full()
                    .py(px(6.));
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(("arquivos-coluna", id as u64))
                            .flex_none()
                            .max_h(px(124.))
                            .overflow_y_scroll()
                            .py(px(4.))
                            .flex()
                            .flex_col()
                            .children(rows),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .mx(px(8.))
                            .rounded(px(8.))
                            .overflow_hidden()
                            .bg(raised())
                            .child(list),
                    )
                    .into_any_element()
            }
        };
        div()
            .flex_1()
            .min_w(px(340.))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(line())
            .child(
                div()
                    .flex_none()
                    .px(px(14.))
                    .pt(px(12.))
                    .pb(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(status_mark(status))
                            .children(agent_icon(&task.harness).map(|i| i.size(px(14.))))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(agent),
                            )
                            .when(kept, |d| {
                                d.child(
                                    div().text_size(px(12.)).text_color(green()).child("escolhida"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(12.))
                            .text_color(faint())
                            .child(self.status_text(id, cx))
                            .child(count)
                            .child(stat(added, removed)),
                    ),
            )
            .child(body)
            .child(
                div()
                    .flex_none()
                    .p(px(8.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(quiet(
                        ("abrir-coluna", id as u64),
                        "Abrir terminal",
                        cx.listener(move |this, _, window, cx| this.select_task(id, window, cx)),
                    ))
                    .when(!kept, |d| {
                        d.child(secondary(
                            ("ficar", id as u64),
                            "Ficar com esta",
                            cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.keep(id, window, cx)
                            }),
                        ))
                    }),
            )
            .into_any_element()
    }
}

/// O que o "Novo terminal" diz sobre o worktree quando há vários agentes.
pub fn compare_note(form: &NewTaskForm) -> &'static str {
    if form.can_isolate {
        "Um worktree por agente, cada um com sua branch. Sua pasta não muda."
    } else {
        "Comparar precisa de um projeto com git e pelo menos um commit."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_attempt_keeps_the_agent_in_the_branch() {
        let long = "adicionar testes de integração para o módulo de pagamentos";
        for id in ["claude", "opencode"] {
            let branch = git::slug(&group_branch(long, id));
            assert!(branch.ends_with(&format!("-{id}")) && branch.len() <= 36, "{branch}");
        }
        assert_eq!(git::slug(&group_branch("12 frete", "codex")), "12-frete-codex");
        assert!(attempt_title("Codex", long).starts_with("Codex · "));
    }
}
