//! Paleta de comandos.

use gpui::{
    div, prelude::*, px, Action, AnyElement, Context, Entity, ScrollHandle, SharedString,
    Subscription, Window,
};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    Icon,
};
use gpui_kit_assets::IconName as Lucide;

use super::{
    compare::CompareGroup,
    delivery::{CommitChanges, OpenInEditor},
    issues::FromIssue,
    modals::Modal,
    panels::{SplitDown, SplitRight},
    prompts::SavedPrompts,
    theme::*,
    widgets::*,
    workspace::*,
};
use crate::term::{Search, Status};

pub struct Palette {
    pub query: Entity<InputState>,
    pub index: usize,
    pub scroll: ScrollHandle,
    _sub: Subscription,
}

enum Entry {
    Task(i64),
    Command(Lucide, Box<dyn Action>),
}

struct Item {
    label: String,
    hint: SharedString,
    entry: Entry,
}

impl Workspace {
    pub fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.modal, Some(Modal::Palette(_))) {
            self.close_modal(window, cx);
            return;
        }
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder("Buscar terminal ou comando"));
        let sub =
            cx.subscribe_in(
                &query,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        if let Some(Modal::Palette(p)) = &mut this.modal {
                            p.index = 0;
                            p.scroll.scroll_to_item(0);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.run_palette(None, window, cx),
                    _ => {}
                },
            );
        let palette =
            Palette { query: query.clone(), index: 0, scroll: ScrollHandle::new(), _sub: sub };
        self.open_modal(Modal::Palette(palette), window, cx);
        query.update(cx, |q, cx| q.focus(window, cx));
    }

    pub fn move_palette(&mut self, step: isize, cx: &mut Context<Self>) -> bool {
        if self.move_list(step, cx) {
            return true;
        }
        if self.move_commands(step, cx) {
            return true;
        }
        let Some(Modal::Palette(p)) = &self.modal else { return false };
        let n = self.palette_items(p, cx).len() as isize;
        if let Some(Modal::Palette(p)) = &mut self.modal {
            if n > 0 {
                p.index = (p.index as isize + step).rem_euclid(n) as usize;
                p.scroll.scroll_to_item(p.index);
            }
        }
        cx.notify();
        true
    }

    fn run_palette(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Palette(p)) = &self.modal else { return };
        let mut items = self.palette_items(p, cx);
        let index = index.unwrap_or(p.index);
        if index >= items.len() {
            return;
        }
        let entry = items.swap_remove(index).entry;
        self.close_modal(window, cx);
        match entry {
            Entry::Task(id) => self.open_task(id, window, cx),
            // Os atalhos só voltam a valer quando a tela for redesenhada sem esta janela:
            // o primeiro quadro redesenha, o segundo já encontra quem atende.
            Entry::Command(_, action) => window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| window.dispatch_action(action, cx));
            }),
        }
    }

    fn palette_items(&self, p: &Palette, cx: &Context<Self>) -> Vec<Item> {
        let commands: Vec<(&str, &str, Lucide, Box<dyn Action>)> = vec![
            ("Começar Ralph", "", Lucide::Repeat, Box::new(StartRalph)),
            ("Novo terminal", "Ctrl Shift N", Lucide::Plus, Box::new(NewTask)),
            ("Começar de uma issue", "Ctrl Shift I", Lucide::CircleDot, Box::new(FromIssue)),
            ("Pedidos salvos", "Ctrl Shift S", Lucide::Bookmark, Box::new(SavedPrompts)),
            ("Comparar tentativas", "", Lucide::Columns3, Box::new(CompareGroup)),
            (
                "Ir para quem está esperando",
                "Ctrl Shift J",
                Lucide::ArrowRight,
                Box::new(NextWaiting),
            ),
            (
                "Mostrar ou esconder alterações",
                "Ctrl Shift D",
                Lucide::GitCompare,
                Box::new(ToggleChanges),
            ),
            (
                "Commitar as alterações",
                "Ctrl Shift G",
                Lucide::GitCommitHorizontal,
                Box::new(CommitChanges),
            ),
            ("Abrir no editor", "Ctrl Shift Y", Lucide::SquarePen, Box::new(OpenInEditor)),
            ("Abrir shell", "Ctrl Shift T", Lucide::SquareTerminal, Box::new(NewShell)),
            (
                "Fila: escrever o próximo pedido",
                "Ctrl Shift L",
                Lucide::ListOrdered,
                Box::new(super::attention::ToggleQueue),
            ),
            ("Renomear terminal", "Ctrl Shift R", Lucide::Pencil, Box::new(RenameTask)),
            ("Abrir a pasta do terminal", "Ctrl Shift E", Lucide::FolderOpen, Box::new(OpenFolder)),
            ("Abrir projeto", "Ctrl Shift O", Lucide::FolderPlus, Box::new(AddProject)),
            ("Desenhar fluxos", "Ctrl Shift F", Lucide::Workflow, Box::new(ShowFlows)),
            ("Configurar agentes", "Ctrl Shift H", Lucide::Bot, Box::new(ShowHarnesses)),
            (
                "Mostrar ou esconder barra lateral",
                "Ctrl Shift B",
                Lucide::PanelLeft,
                Box::new(ToggleSidebar),
            ),
            ("Próxima aba", "Ctrl Tab", Lucide::ArrowRight, Box::new(NextTab)),
            ("Fechar aba", "Ctrl Shift W", Lucide::X, Box::new(CloseTab)),
            ("Dividir à direita", "Ctrl Shift X", Lucide::Columns2, Box::new(SplitRight)),
            ("Dividir embaixo", "Ctrl Shift Z", Lucide::Rows2, Box::new(SplitDown)),
            ("Buscar no terminal", "Ctrl Shift K", Lucide::Search, Box::new(Search)),
            ("Remover terminal", "", Lucide::Trash, Box::new(RemoveTask)),
            ("Arquivar terminal", "Ctrl Shift A", Lucide::Archive, Box::new(ArchiveTask)),
            ("Comandos do projeto", "Ctrl Shift M", Lucide::Play, Box::new(ShowCommands)),
            ("Sair", "Ctrl Shift Q", Lucide::LogOut, Box::new(Quit)),
        ];
        let typed = p.query.read(cx).value().to_string();
        // Como em outros editores: ">" procura só entre os comandos.
        let (only_commands, query) = match typed.trim_start().strip_prefix('>') {
            Some(rest) => (true, rest.trim().to_string()),
            None => (false, typed.trim().to_string()),
        };
        let mut found: Vec<(i32, Item)> = vec![];
        // Arquivados só quando há o que procurar, e depois dos outros.
        let archived = self.archive.list.iter().map(|t| t.id).filter(|_| !query.is_empty());
        for id in self.ordered_tasks().into_iter().chain(archived).filter(|_| !only_commands) {
            let Some(task) = self.any_task(id) else { continue };
            let gone = self.archive.has(id);
            let Some(project) = self.project(task.project_id) else { continue };
            // O nome do projeto também encontra, mas vale menos que o do terminal.
            let points = score(&query, &task.title)
                .into_iter()
                .chain(score(&query, &project.name).map(|s| s + 40))
                .chain(score(&query, "arquivado").filter(|s| gone && *s < 100).map(|s| s + 60))
                .min();
            let Some(points) = points else { continue };
            // Sem busca, quem espera a pessoa vem primeiro.
            let points = match self.status(id, cx) {
                Some(Status::NeedsReply) if query.is_empty() => -3,
                Some(Status::Done) if query.is_empty() => -2,
                Some(Status::Working) if query.is_empty() => -1,
                _ => points,
            };
            let points = if gone { points + 50 } else { points };
            found.push((
                points,
                Item {
                    label: task.title.clone(),
                    hint: if gone {
                        format!("arquivado · {}", project.name).into()
                    } else {
                        project.name.clone().into()
                    },
                    entry: Entry::Task(id),
                },
            ));
        }
        let mut orders: Vec<(i32, Item)> = commands
            .into_iter()
            .filter_map(|(label, hint, icon, action)| {
                let item = Item {
                    label: label.into(),
                    hint: hint.into(),
                    entry: Entry::Command(icon, action),
                };
                Some((score(&query, label)?, item))
            })
            .collect();
        found.sort_by_key(|(s, _)| *s);
        orders.sort_by_key(|(s, _)| *s);
        // Os grupos não se misturam; o que tem o melhor resultado abre a lista.
        let first = |list: &[(i32, Item)]| list.first().map_or(i32::MAX, |(s, _)| *s);
        if first(&orders) < first(&found) && !query.is_empty() {
            orders.append(&mut found);
            found = orders;
        } else {
            found.append(&mut orders);
        }
        found.into_iter().map(|(_, item)| item).collect()
    }

    pub fn render_palette(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let items = self.palette_items(p, cx);
        let empty = items.is_empty();
        let mut group = None;
        let rows = items
            .into_iter()
            .enumerate()
            .map(|(i, item)| {
                let on = i == p.index;
                let is_task = matches!(item.entry, Entry::Task(_));
                let label = (group.replace(is_task) != Some(is_task)).then_some(if is_task {
                    "Terminais"
                } else {
                    "Comandos"
                });
                let mut state = None;
                let lead = match &item.entry {
                    Entry::Task(id) => {
                        let status = self.status(*id, cx);
                        state = match status {
                            Some(Status::NeedsReply) => Some(coral()),
                            Some(Status::Done) => Some(green()),
                            Some(Status::Working) => Some(muted()),
                            Some(Status::Exited(code)) if code != 0 => Some(coral()),
                            _ => None,
                        }
                        .map(|color| (self.status_text(*id, cx), color));
                        if self.archive.has(*id) {
                            Icon::new(Lucide::Archive)
                                .size(px(13.))
                                .text_color(faint())
                                .into_any_element()
                        } else {
                            status_mark(status).into_any_element()
                        }
                    }
                    Entry::Command(icon, _) => {
                        Icon::new(*icon).size(px(15.)).text_color(faint()).into_any_element()
                    }
                };
                let row = div()
                    .id(("item", i))
                    .h(px(36.))
                    .px(px(12.))
                    .mx(px(6.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(13.5))
                    .cursor_pointer()
                    .when(on, |d| d.bg(selected()))
                    .when(!on, |d| d.hover(|s| s.bg(hover())))
                    .child(div().w(px(16.)).flex_none().flex().justify_center().child(lead))
                    .child(div().flex_1().min_w_0().truncate().child(item.label))
                    .children(state.map(|(text, color)| {
                        div().flex_none().text_size(px(12.)).text_color(color).child(text)
                    }))
                    .map(|d| {
                        if is_task {
                            d.child(
                                div()
                                    .flex_none()
                                    .max_w(px(180.))
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(faint())
                                    .child(item.hint),
                            )
                        } else if item.hint.is_empty() {
                            d
                        } else {
                            d.child(keycap(item.hint))
                        }
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_palette(Some(i), window, cx)
                    }));
                div()
                    .flex_none()
                    .children(label.map(|l| {
                        div()
                            .h(px(28.))
                            .px(px(18.))
                            .when(i > 0, |d| d.mt(px(6.)))
                            .flex()
                            .items_center()
                            .text_size(px(12.))
                            .text_color(faint())
                            .child(l)
                    }))
                    .child(row)
            })
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(8.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(line())
                    .child(Input::new(&p.query).appearance(false)),
            )
            .child(
                div()
                    .id("resultados")
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .track_scroll(&p.scroll)
                    .py(px(6.))
                    .flex()
                    .flex_col()
                    .children(rows)
                    .when(empty, |d| {
                        d.child(
                            div()
                                .px(px(18.))
                                .py(px(10.))
                                .text_size(px(13.))
                                .text_color(muted())
                                .child(
                                    "Nada com esse nome. Procure por terminal, projeto ou comando.",
                                ),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// Menor é melhor; `None` quando as letras não aparecem em ordem.
fn score(query: &str, label: &str) -> Option<i32> {
    let (query, label) = (crate::text::fold(query.trim()), crate::text::fold(label));
    if query.is_empty() {
        return Some(0);
    }
    if let Some(at) = label.find(&query) {
        let word = at == 0 || label[..at].ends_with(' ');
        return Some(if word { 0 } else { 1 } + at as i32);
    }
    let (mut gaps, mut last) = (100, None);
    let mut chars = label.chars().enumerate();
    for q in query.chars().filter(|c| !c.is_whitespace()) {
        let (at, _) = chars.find(|(_, c)| *c == q)?;
        gaps += last.map_or(0, |l| (at - l - 1) as i32);
        last = Some(at);
    }
    Some(gaps)
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn matching() {
        assert_eq!(score("", "x"), Some(0));
        assert!(score("alteracoes", "Mostrar alterações").is_some());
        assert!(score("nov", "Nova tarefa") < score("nov", "Abrir novo"));
        assert!(score("nt", "Nova tarefa").is_some());
        assert_eq!(score("zz", "Nova tarefa"), None);
    }
}
