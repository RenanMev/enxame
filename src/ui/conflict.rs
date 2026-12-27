//! Liga as leituras do git ao aviso de conflito: barra lateral e painel de alterações.

use std::collections::HashMap;

use gpui::{div, prelude::*, px, AnyElement, Context, SharedString};
use gpui_component::{tooltip::Tooltip, Icon};
use gpui_kit_assets::IconName as Lucide;

use super::{theme::*, widgets::*, workspace::*};
use crate::{
    conflict::{self, Clashes, Joined, Level, Side, Spans},
    git::{self, FileChange},
};

#[derive(Default)]
pub struct Radar {
    /// A última lista de arquivos lida de cada tarefa.
    files: HashMap<i64, Vec<FileChange>>,
    spans: HashMap<i64, Spans>,
    /// Leitura de trechos em andamento; só a resposta mais nova vale.
    asking: HashMap<i64, u64>,
    sent: u64,
    /// Quem já juntou o trabalho de quem.
    joined: Joined,
    joined_sent: u64,
    found: HashMap<i64, Clashes>,
}

impl Workspace {
    fn sides(&self) -> Vec<Side<'_>> {
        self.tasks
            .iter()
            .filter_map(|t| {
                Some(Side {
                    task: t.id,
                    project: t.project_id,
                    dir: &t.dir,
                    base: t.base_commit.as_deref(),
                    files: self.radar.files.get(&t.id)?,
                    spans: self.radar.spans.get(&t.id),
                })
            })
            .collect()
    }

    fn recompute_clashes(&mut self, cx: &mut Context<Self>) {
        let found = conflict::find(&self.sides(), &self.radar.joined);
        if found != self.radar.found {
            self.radar.found = found;
            cx.notify();
        }
    }

    /// Chamado por quem já leu as alterações. `reread`: o terminal mudou de estado, então
    /// o conteúdo pode ter mudado mesmo com as mesmas contagens.
    pub fn note_files(
        &mut self,
        id: i64,
        files: &[FileChange],
        reread: bool,
        cx: &mut Context<Self>,
    ) {
        if self.task(id).is_none() {
            return;
        }
        let changed = self.radar.files.get(&id).map(Vec::as_slice) != Some(files);
        if changed {
            self.radar.files.insert(id, files.to_vec());
        }
        let wanted = conflict::wanted(&self.sides());
        if (changed || reread) && !wanted.iter().any(|(task, _)| *task == id) {
            // Ninguém compara agora; quando comparar, tem de ler de novo.
            self.radar.spans.remove(&id);
            self.radar.asking.remove(&id);
        }
        self.recompute_clashes(cx);
        if changed || reread {
            self.read_joined(cx);
        }
        for (task, paths) in wanted {
            let fresh = task == id && (changed || reread);
            let read = self.radar.spans.get(&task);
            let missing = paths.iter().any(|p| read.is_none_or(|m| !m.contains_key(p)));
            if fresh || (missing && !self.radar.asking.contains_key(&task)) {
                self.read_spans(task, paths, cx);
            }
        }
    }

    /// Depois de um merge, os dois lados continuam diferentes da base nos mesmos trechos,
    /// mas não há mais o que conflitar.
    fn read_joined(&mut self, cx: &mut Context<Self>) {
        let mut pairs = vec![];
        for (task, clashes) in conflict::find(&self.sides(), &Joined::new()) {
            for clash in clashes.values().flatten() {
                pairs.push((task, clash.other));
            }
        }
        pairs.sort_unstable();
        pairs.dedup();
        let work: Vec<_> = pairs
            .into_iter()
            .filter_map(|(a, b)| {
                Some(((a, b), self.task(a)?.dir.clone(), self.task(b)?.dir.clone()))
            })
            .collect();
        self.radar.joined_sent += 1;
        let ticket = self.radar.joined_sent;
        let work = cx.background_spawn(async move {
            work.into_iter()
                .filter_map(|(pair, a, b)| Some((pair, git::joined(&a, &b)?)))
                .collect::<Joined>()
        });
        cx.spawn(async move |this, cx| {
            let joined = work.await;
            this.update(cx, |this, cx| {
                if this.radar.joined_sent == ticket {
                    this.radar.joined = joined;
                    this.recompute_clashes(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn read_spans(&mut self, id: i64, paths: Vec<String>, cx: &mut Context<Self>) {
        let Some(task) = self.task(id) else { return };
        let (dir, Some(base)) = (task.dir.clone(), task.base_commit.clone()) else { return };
        self.radar.sent += 1;
        let ticket = self.radar.sent;
        self.radar.asking.insert(id, ticket);
        let work = cx.background_spawn(async move {
            let mut spans = conflict::parse_spans(&git::bare_diff(&dir, &base, &paths)?);
            // Quem não tem trecho (só o modo mudou) não deve ser pedido de novo.
            for path in paths {
                spans.entry(path).or_default();
            }
            anyhow::Ok(spans)
        });
        cx.spawn(async move |this, cx| {
            let spans = work.await;
            this.update(cx, |this, cx| {
                if this.radar.asking.get(&id) != Some(&ticket) {
                    return;
                }
                this.radar.asking.remove(&id);
                // Sem os trechos, o aviso fica no nível do arquivo.
                match spans {
                    Ok(spans) => this.radar.spans.insert(id, spans),
                    Err(_) => this.radar.spans.remove(&id),
                };
                this.recompute_clashes(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn forget_files(&mut self, id: i64, cx: &mut Context<Self>) {
        self.radar.files.remove(&id);
        self.radar.spans.remove(&id);
        self.radar.asking.remove(&id);
        self.radar.joined.retain(|(a, b), _| *a != id && *b != id);
        self.recompute_clashes(cx);
    }

    fn title_of(&self, id: i64) -> String {
        self.task(id).map(|t| t.title.clone()).unwrap_or_default()
    }

    /// O sinal na linha da barra lateral.
    pub fn render_clash_mark(&self, id: i64, place: &'static str) -> Option<AnyElement> {
        let clashes = self.radar.found.get(&id)?;
        // Por tarefa: quantos arquivos em comum e se algum trecho bate.
        let mut others: Vec<(i64, usize, bool)> = vec![];
        for c in clashes.values().flatten() {
            let at = others.iter().position(|o| o.0 == c.other).unwrap_or_else(|| {
                others.push((c.other, 0, false));
                others.len() - 1
            });
            others[at].1 += 1;
            others[at].2 |= c.level == Level::Lines;
        }
        let bad = others.iter().any(|o| o.2);
        let lines: Vec<String> = others
            .iter()
            .map(|(other, n, lines)| {
                let files = if *n == 1 { "1 arquivo".into() } else { format!("{n} arquivos") };
                let what = if *lines { "mesmos trechos que" } else { "também em" };
                format!("{files}: {what} {}", self.title_of(*other))
            })
            .collect();
        Some(
            div()
                .id(SharedString::from(format!("conflito-{place}-{id}")))
                .flex_none()
                .child(
                    Icon::new(if bad { Lucide::TriangleAlert } else { Lucide::Files })
                        .size(px(12.))
                        .text_color(if bad { coral() } else { faint() }),
                )
                .tooltip(move |window, cx| {
                    let lines = lines.clone();
                    Tooltip::element(move |_, _| {
                        div().flex().flex_col().children(lines.iter().cloned())
                    })
                    .build(window, cx)
                })
                .into_any_element(),
        )
    }

    /// No painel de alterações: quem mais mexe neste arquivo, com um clique para ir lá.
    pub fn render_also_in(
        &self,
        index: usize,
        path: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let clashes = self.radar.found.get(&self.active?)?.get(path)?;
        let first = *clashes.first()?;
        let bad = first.level == Level::Lines;
        let prefix = if bad { "mesmo trecho em" } else { "também em" };
        let more = clashes.len() - 1;
        let label = format!("{prefix} {}", self.title_of(first.other));
        let all: Vec<String> = clashes.iter().map(|c| self.title_of(c.other)).collect();
        let hint: SharedString = format!(
            "{} {}. Clique para ir até lá.",
            if bad { "Os trechos se sobrepõem com" } else { "O mesmo arquivo muda em" },
            all.join(", ")
        )
        .into();
        let path = path.to_string();
        Some(
            div()
                .id(("tambem", index))
                .min_w_0()
                .overflow_hidden()
                .max_w(px(230.))
                .h(px(22.))
                .px(px(6.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(11.5))
                .text_color(if bad { coral() } else { faint() })
                .hover(|s| s.bg(line_strong()).text_color(if bad { coral() } else { text() }))
                .tab_index(0)
                .focus_visible(ring)
                .tooltip(tip(hint))
                .child(div().min_w_0().truncate().child(label))
                .when(more > 0, |d| d.child(div().flex_none().child(format!("+{more}"))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.select_task(first.other, window, cx);
                    this.select_file(path.clone(), cx);
                }))
                .into_any_element(),
        )
    }
}
