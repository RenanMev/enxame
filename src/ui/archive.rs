//! Terminais arquivados: saem da lista sem perder worktree, branch nem conversa.
//!
//! Ficam numa lista à parte, fora de `Workspace::tasks`. Assim contagens, atalhos e
//! conflitos não precisam saber que eles existem.

use anyhow::Result;
use gpui::{
    div, prelude::*, px, AnimationExt, AnyElement, Context, Entity, Focusable as _, FontWeight,
    SharedString, Subscription, Window,
};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    Icon, IconName,
};
use gpui_kit_assets::IconName as Lucide;

use super::{modals::Modal, motion, theme::*, widgets::*, workspace::*};
use crate::{
    store::{Store, Task},
    term::Status,
};

#[derive(Default)]
pub struct Arquivo {
    pub list: Vec<Task>,
    open: bool,
    search: Option<(Entity<InputState>, Subscription)>,
}

impl Arquivo {
    /// Separa o que está arquivado do que aparece na barra lateral.
    pub fn split(store: &Store, tasks: Vec<Task>) -> Result<(Vec<Task>, Self)> {
        let ids = store.archived_ids()?;
        let (list, rest): (Vec<_>, Vec<_>) = tasks.into_iter().partition(|t| ids.contains(&t.id));
        Ok((rest, Self { list, ..Default::default() }))
    }

    pub fn has(&self, id: i64) -> bool {
        self.list.iter().any(|t| t.id == id)
    }

    fn count_in(&self, project: i64) -> usize {
        self.list.iter().filter(|t| t.project_id == project).count()
    }
}

impl Store {
    pub fn set_archived(&self, task: i64, archived: bool) -> Result<()> {
        self.db.execute(
            "UPDATE task SET archived = ?2 WHERE id = ?1",
            rusqlite::params![task, archived],
        )?;
        Ok(())
    }

    pub fn archived_ids(&self) -> Result<Vec<i64>> {
        let mut q = self.db.prepare("SELECT id FROM task WHERE archived != 0")?;
        let rows = q.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

impl Workspace {
    /// A tarefa, arquivada ou não.
    pub fn any_task(&self, id: i64) -> Option<&Task> {
        self.task(id).or_else(|| self.archive.list.iter().find(|t| t.id == id))
    }

    /// Por que o projeto ainda não pode sair da lista.
    pub fn archived_block(&self, project: i64) -> Option<String> {
        match self.archive.count_in(project) {
            0 => None,
            1 => {
                Some("Este projeto tem 1 terminal arquivado. Remova-o em Arquivados antes.".into())
            }
            n => Some(format!(
                "Este projeto tem {n} terminais arquivados. Remova-os em Arquivados antes."
            )),
        }
    }

    /// Arquivar fecha os terminais; só pergunta quando há algo rodando neles.
    pub fn ask_archive(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.task(id).is_none() {
            return;
        }
        let busy = self.status(id, cx) == Some(Status::NeedsReply)
            || self.anything_working(id, cx)
            || self.running_commands(id, cx) > 0;
        if busy {
            self.open_modal(Modal::ConfirmArchive(id), window, cx);
        } else {
            self.archive(id, window, cx);
        }
    }

    pub fn archive(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        let order = self.ordered_tasks();
        let Some(at) = self.tasks.iter().position(|t| t.id == id) else { return };
        if let Err(e) = self.store.set_archived(id, true) {
            self.say(format!("Não arquivei: {e:#}"), true, cx);
            return;
        }
        // Parado, o fluxo não estranha os terminais que vão fechar agora.
        if let Some(live) = self.runs.get_mut(&id) {
            live.run.pause();
            if let Err(e) = self.store.save_run(id, &live.run) {
                eprintln!("enxame: não gravei o fluxo: {e:#}");
            }
        }
        self.pause_queue(id);
        self.terminals.remove(&id);
        self.drop_proofs();
        if self.renaming.as_ref().is_some_and(|r| r.task == id) {
            self.renaming = None;
        }
        let task = self.tasks.remove(at);
        let title = task.title.clone();
        self.archive.list.push(task);
        self.forget_files(id, cx);
        if self.active == Some(id) {
            // O vizinho de baixo; no fim da lista, o de cima.
            let here = order.iter().position(|t| *t == id).unwrap_or(0);
            let next = order.get(here + 1).or_else(|| order.get(here.wrapping_sub(1))).copied();
            self.active = None;
            self.changes = Changes::default();
            match next.filter(|_| self.page == Page::Task) {
                Some(next) => self.select_task(next, window, cx),
                None => self.active = next,
            }
        }
        // Vindo de uma confirmação, o teclado ficaria numa janela que já fechou.
        self.focus_terminal(window, cx);
        self.say_with(
            format!("“{title}” arquivado."),
            "Desfazer",
            move |this, window, cx| this.restore(id, window, cx),
            cx,
        );
    }

    pub fn restore(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.archive.list.iter().position(|t| t.id == id) else { return };
        if let Err(e) = self.store.set_archived(id, false) {
            self.say(format!("Não restaurei: {e:#}"), true, cx);
            return;
        }
        let task = self.archive.list.remove(at);
        // A lista segue a ordem de criação.
        let to = self.tasks.partition_point(|t| t.id < id);
        self.tasks.insert(to, task);
        self.dismiss_toast(cx);
        // Uma busca antiga esconderia o próximo que se procurar.
        if let Some((input, _)) = &self.archive.search {
            input.clone().update(cx, |i, cx| i.set_value("", window, cx));
        }
        self.select_task(id, window, cx);
        self.refresh_totals(id, cx);
    }

    /// Da busca: abre o terminal, tirando do arquivo se preciso.
    pub fn open_task(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.archive.has(id) {
            self.restore(id, window, cx);
        } else {
            self.select_task(id, window, cx);
        }
    }

    fn toggle_archived(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.archive.open = !self.archive.open;
        if self.archive.open && self.archive.search.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Buscar arquivados"));
            let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => {
                        if let Some(id) = this.found_archived(cx).first().copied() {
                            this.restore(id, window, cx);
                        }
                    }
                    _ => {}
                }
            });
            self.archive.search = Some((input, sub));
        }
        cx.notify();
    }

    /// Esc no campo de busca: limpa e devolve o teclado ao terminal.
    pub fn leave_archive_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((input, _)) = &self.archive.search else { return false };
        let input = input.clone();
        if !input.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        input.update(cx, |i, cx| i.set_value("", window, cx));
        self.focus_terminal(window, cx);
        cx.notify();
        true
    }

    /// Os mais novos primeiro, filtrados pela busca.
    fn found_archived(&self, cx: &Context<Self>) -> Vec<i64> {
        let query = self
            .archive
            .search
            .as_ref()
            .map(|(i, _)| i.read(cx).value().to_string())
            .unwrap_or_default();
        self.archive
            .list
            .iter()
            .rev()
            .filter(|t| {
                let project = self.project(t.project_id).map_or("", |p| p.name.as_str());
                crate::text::matches(&query, &format!("{} {project}", t.title))
            })
            .map(|t| t.id)
            .collect()
    }

    /// No fim da barra lateral, recolhido até a pessoa pedir.
    pub fn render_archived(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.archive.list.len();
        if count == 0 {
            return None;
        }
        let open = self.archive.open;
        let header = div()
            .id("arquivados")
            .h(px(32.))
            .mx(px(8.))
            .px(px(10.))
            .rounded(px(7.))
            .flex()
            .items_center()
            .gap(px(10.))
            .text_size(px(12.))
            .text_color(faint())
            .cursor_pointer()
            .hover(|s| s.bg(hover()).text_color(text()))
            .tab_index(0)
            .focus_visible(ring)
            .child(Icon::new(IconName::ChevronRight).size(px(14.)).with_spring(
                "seta-arquivados",
                motion::toggle(open),
                |icon, t| icon.rotate(gpui::radians(std::f32::consts::FRAC_PI_2 * t)),
            ))
            .child(format!("Arquivados ({count})"))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_archived(window, cx)));
        let found = self.found_archived(cx);
        let empty = found.is_empty();
        let height = 42. + 34. * found.len().max(1) as f32;
        let body = {
            let rows = found.into_iter().filter_map(|id| self.archived_row(id, cx));
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                // Fechado, o campo sai: o Tab não pode parar no que não se vê.
                .child(
                    div().flex_none().h(px(40.)).px(px(8.)).py(px(4.)).children(
                        self.archive
                            .search
                            .as_ref()
                            .filter(|_| open)
                            .map(|(input, _)| Input::new(input)),
                    ),
                )
                .children(rows.collect::<Vec<_>>())
                .when(empty, |d| {
                    d.child(
                        div()
                            .px(px(18.))
                            .py(px(6.))
                            .text_size(px(12.5))
                            .text_color(muted())
                            .child("Nenhum arquivado com esse nome."),
                    )
                })
        };
        Some(
            div()
                .mt(px(8.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(header)
                .child(motion::reveal("lista-arquivados", height, open, body))
                .into_any_element(),
        )
    }

    fn archived_row(&self, id: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let task = self.archive.list.iter().find(|t| t.id == id)?;
        let project = self.project(task.project_id).map(|p| p.name.clone()).unwrap_or_default();
        let hint: SharedString =
            format!("{} · {project}. Clique para restaurar.", task.title).into();
        let small = |b: gpui::Stateful<gpui::Div>| {
            b.size(px(24.)).tab_index(0).tab_stop(self.archive.open).focus_visible(ring)
        };
        Some(
            div()
                .id(("arquivado", id as u64))
                .h(px(32.))
                .mx(px(8.))
                .pl(px(34.))
                .pr(px(4.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .gap(px(2.))
                .cursor_pointer()
                .hover(|s| s.bg(hover()))
                .tooltip(tip(hint))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .text_color(muted())
                        .child(task.title.clone()),
                )
                .child(small(icon_button(
                    ("restaurar", id as u64),
                    Lucide::ArchiveRestore,
                    "Restaurar",
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.restore(id, window, cx)
                    }),
                )))
                .child(small(icon_button(
                    ("apagar-arquivado", id as u64),
                    Lucide::Trash,
                    "Remover de vez",
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.ask_remove_task(id, window, cx)
                    }),
                )))
                .on_click(cx.listener(move |this, _, window, cx| this.restore(id, window, cx)))
                .into_any_element(),
        )
    }

    pub fn render_archive_confirm(&self, id: i64, cx: &mut Context<Self>) -> AnyElement {
        let title = self.task(id).map(|t| t.title.clone()).unwrap_or_default();
        // Pelo comando, não pelo estado: o agente pode ter parado com a pergunta já aberta.
        let what = if self.running_commands(id, cx) > 0 {
            "Há um comando do projeto rodando nele."
        } else if self.status(id, cx) == Some(Status::NeedsReply) {
            "Ele está esperando uma resposta sua."
        } else {
            "Ele está trabalhando."
        };
        div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("Arquivar “{title}”?")),
            )
            .child(div().text_size(px(13.)).line_height(px(20.)).text_color(muted()).child(
                format!(
                    "{what} Arquivar fecha os terminais dele e interrompe o que estiver rodando. \
                 A pasta, a branch e a conversa ficam."
                ),
            ))
            .child(
                div()
                    .pt(px(4.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(quiet(
                        "cancelar",
                        "Cancelar",
                        cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                    ))
                    .child(danger(
                        "arquivar",
                        "Arquivar mesmo assim",
                        cx.listener(move |this, _, window, cx| this.archive(id, window, cx)),
                    )),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn archiving_survives_reopening_and_old_databases_gain_the_column() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("d.db");
        rusqlite::Connection::open(&file)
            .unwrap()
            .execute_batch(
                "CREATE TABLE project (id INTEGER PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL UNIQUE);
                 CREATE TABLE task (id INTEGER PRIMARY KEY, project_id INTEGER NOT NULL, title TEXT NOT NULL,
                    harness TEXT NOT NULL, dir TEXT NOT NULL, branch TEXT, base_commit TEXT);
                 INSERT INTO project VALUES (1, 'loja', '/tmp/loja');
                 INSERT INTO task VALUES (1, 1, 'Antiga', 'claude', '/tmp/loja', NULL, NULL);",
            )
            .unwrap();
        let store = Store::open(&file).unwrap();
        assert!(store.archived_ids().unwrap().is_empty());
        let mut new = store.tasks().unwrap().remove(0);
        new.dir = Path::new("/tmp/w").into();
        store.add_task(&mut new).unwrap();
        store.set_archived(1, true).unwrap();
        drop(store);
        let store = Store::open(&file).unwrap();
        let (tasks, archive) = Arquivo::split(&store, store.tasks().unwrap()).unwrap();
        assert_eq!(tasks.iter().map(|t| t.id).collect::<Vec<_>>(), [new.id]);
        assert!(archive.has(1) && archive.count_in(1) == 1);
        store.set_archived(1, false).unwrap();
        assert!(store.archived_ids().unwrap().is_empty());
    }
}
