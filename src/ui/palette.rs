//! Paleta de comandos.

use gpui::{div, prelude::*, px, Action, AnyElement, Context, Entity, SharedString, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState};

use super::{modals::Modal, theme::*, widgets::*, workspace::*};

pub struct Palette {
    pub query: Entity<InputState>,
    pub index: usize,
    _sub: Subscription,
}

enum Entry {
    Task(i64),
    Command(Box<dyn Action>),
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
        let query = cx
            .new(|cx| InputState::new(window, cx).placeholder("Buscar tarefa ou comando"));
        let sub = cx.subscribe_in(&query, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    if let Some(Modal::Palette(p)) = &mut this.modal {
                        p.index = 0;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.run_palette(None, window, cx),
                _ => {}
            }
        });
        let palette = Palette { query: query.clone(), index: 0, _sub: sub };
        self.open_modal(Modal::Palette(palette), window, cx);
        query.update(cx, |q, cx| q.focus(window, cx));
    }

    pub fn move_palette(&mut self, step: isize, cx: &mut Context<Self>) -> bool {
        let Some(Modal::Palette(p)) = &self.modal else { return false };
        let n = self.palette_items(p, cx).len() as isize;
        if let Some(Modal::Palette(p)) = &mut self.modal {
            if n > 0 {
                p.index = (p.index as isize + step).rem_euclid(n) as usize;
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
            Entry::Task(id) => self.select_task(id, window, cx),
            Entry::Command(action) => window.dispatch_action(action, cx),
        }
    }

    fn palette_items(&self, p: &Palette, cx: &Context<Self>) -> Vec<Item> {
        let commands: [(&str, &str, Box<dyn Action>); 10] = [
            ("Nova tarefa", "Ctrl Shift N", Box::new(NewTask)),
            ("Ir para quem está esperando", "Ctrl Shift J", Box::new(NextWaiting)),
            ("Mostrar ou esconder alterações", "Ctrl Shift D", Box::new(ToggleChanges)),
            ("Novo terminal nesta tarefa", "Ctrl Shift T", Box::new(NewShell)),
            ("Abrir projeto", "Ctrl Shift O", Box::new(AddProject)),
            ("Configurar agentes", "Ctrl Shift H", Box::new(ShowHarnesses)),
            ("Mostrar ou esconder barra lateral", "Ctrl Shift B", Box::new(ToggleSidebar)),
            ("Próxima aba", "Ctrl Tab", Box::new(NextTab)),
            ("Fechar aba", "Ctrl Shift W", Box::new(CloseTab)),
            ("Sair", "Ctrl Shift Q", Box::new(Quit)),
        ];
        let query = p.query.read(cx).value().to_string();
        let tasks = self.ordered_tasks().into_iter().filter_map(|id| {
            let task = self.task(id)?;
            let project = self.project(task.project_id)?;
            Some(Item {
                label: task.title.clone(),
                hint: project.name.clone().into(),
                entry: Entry::Task(id),
            })
        });
        let commands = commands.into_iter().map(|(label, hint, action)| Item {
            label: label.into(),
            hint: hint.into(),
            entry: Entry::Command(action),
        });
        let mut scored: Vec<(i32, Item)> = tasks
            .chain(commands)
            .filter_map(|item| Some((score(&query, &item.label)?, item)))
            .collect();
        scored.sort_by_key(|(s, _)| *s);
        scored.into_iter().map(|(_, item)| item).take(12).collect()
    }

    pub fn render_palette(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let items = self.palette_items(p, cx);
        let empty = items.is_empty();
        let rows = items.into_iter().enumerate().map(|(i, item)| {
            let on = i == p.index;
            let lead = match &item.entry {
                Entry::Task(id) => status_mark(self.status(*id, cx)).into_any_element(),
                Entry::Command(_) => div().size(px(13.)).into_any_element(),
            };
            let is_task = matches!(item.entry, Entry::Task(_));
            div()
                .id(("item", i))
                .h(px(36.))
                .px(px(12.))
                .mx(px(6.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(13.5))
                .cursor_pointer()
                .when(on, |d| d.bg(selected()))
                .when(!on, |d| d.hover(|s| s.bg(hover())))
                .child(lead)
                .child(div().flex_1().min_w_0().truncate().child(item.label))
                .child(if is_task {
                    div().text_size(px(12.)).text_color(faint()).child(item.hint)
                } else {
                    keycap(item.hint)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_palette(Some(i), window, cx)
                }))
        });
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
            .child(div().py(px(6.)).flex().flex_col().children(rows).when(empty, |d| {
                d.child(
                    div()
                        .px(px(18.))
                        .py(px(10.))
                        .text_size(px(13.))
                        .text_color(muted())
                        .child("Nada com esse nome."),
                )
            }))
            .into_any_element()
    }
}

/// Menor é melhor; `None` quando as letras não aparecem em ordem.
fn score(query: &str, label: &str) -> Option<i32> {
    let fold = |s: &str| {
        s.chars()
            .flat_map(char::to_lowercase)
            .map(|c| match c {
                'á' | 'à' | 'â' | 'ã' => 'a',
                'é' | 'ê' => 'e',
                'í' => 'i',
                'ó' | 'ô' | 'õ' => 'o',
                'ú' | 'ü' => 'u',
                'ç' => 'c',
                c => c,
            })
            .collect::<String>()
    };
    let (query, label) = (fold(query.trim()), fold(label));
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
