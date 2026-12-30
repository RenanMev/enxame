//! Liga as leituras do git ao aviso de conflito: barra lateral e painel de alterações.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui::{div, prelude::*, px, AnyElement, Context, SharedString};
use gpui_component::{tooltip::Tooltip, Icon};
use gpui_kit_assets::IconName as Lucide;

use super::{theme::*, widgets::*, workspace::*};
use crate::{
    conflict::{self, Clashes, Joined, Level, Prints, Side, Spans},
    git::{self, FileChange},
};

#[derive(Default)]
pub struct Radar {
    /// A última lista de arquivos lida de cada tarefa.
    files: HashMap<i64, Vec<FileChange>>,
    /// Trechos e resumos dos arquivos que mais alguém mexe.
    read: HashMap<i64, (Spans, Prints)>,
    /// Leitura de conteúdo em andamento; só a resposta mais nova vale.
    asking: HashMap<i64, u64>,
    sent: u64,
    /// Quem já juntou o trabalho de quem.
    joined: Joined,
    joined_sent: u64,
    found: HashMap<i64, Clashes>,
    dirs: HashMap<i64, PathBuf>,
    polling: bool,
    polled: Option<Instant>,
}

impl Workspace {
    /// Snapshot dos escritores atuais: uma aba viva ou um fluxo em andamento.
    fn writers(&self, cx: &gpui::App) -> Vec<(i64, i64, PathBuf)> {
        self.tasks
            .iter()
            .filter(|t| {
                self.terminals.get(&t.id).is_some_and(|s| {
                    s.tabs.iter().any(|tab| {
                        !matches!(tab.view.read(cx).status(), crate::term::Status::Exited(_))
                    })
                }) || self
                    .runs
                    .get(&t.id)
                    .is_some_and(|l| l.run.progress == crate::flow::engine::Progress::Running)
            })
            .map(|t| (t.id, t.project_id, self.radar.dirs.get(&t.id).unwrap_or(&t.dir).clone()))
            .collect()
    }

    fn shared_with(&self, id: i64, cx: &gpui::App) -> Vec<i64> {
        conflict::shared_directories(&self.writers(cx))
            .into_iter()
            .find(|g| g.contains(&id))
            .unwrap_or_default()
            .into_iter()
            .filter(|other| *other != id)
            .collect()
    }

    /// O git só é relido para quem já tem aviso; a identidade das pastas é atualizada
    /// também para shells sem git. Uma leitura por vez, fora da thread da janela.
    pub fn refresh_radar(&mut self, cx: &mut Context<Self>) {
        if self.radar.polling {
            return;
        }
        let now = Instant::now();
        let reread =
            self.radar.polled.is_none_or(|at| now.duration_since(at) >= Duration::from_secs(10));
        let tasks = self.tasks.clone();
        let found =
            if reread { self.radar.found.keys().copied().collect::<Vec<_>>() } else { vec![] };
        self.radar.polling = true;
        let work = cx.background_spawn(async move {
            tasks
                .iter()
                .map(|task| {
                    let dir = conflict::directory_key(&task.dir);
                    let files = found.contains(&task.id).then(|| read_changes(task).ok()).flatten();
                    (task.id, dir, files)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let read = work.await;
            this.update(cx, |this, cx| {
                this.radar.polling = false;
                if reread {
                    this.radar.polled = Some(now);
                }
                for (id, dir, files) in read {
                    if this.task(id).is_none() {
                        continue;
                    }
                    this.radar.dirs.insert(id, dir);
                    if let Some(files) = files {
                        this.note_files(id, &files, true, cx);
                    }
                }
                this.recompute_clashes(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Um só aviso, acessível mesmo com a barra lateral e o painel fechados.
    pub fn render_conflict_chip(&self, id: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shared = self.shared_with(id, cx);
        let clashes = self.radar.found.get(&id);
        if shared.is_empty() && clashes.is_none_or(|c| c.is_empty()) {
            return None;
        }
        let names = shared.iter().map(|t| self.title_of(*t)).collect::<Vec<_>>();
        let mut hint = if names.is_empty() {
            String::new()
        } else {
            format!("Mesma pasta que {}. As edições aparecem para todos. ", names.join(", "))
        };
        let files = clashes.map_or(0, |c| c.len());
        if files > 0 {
            hint.push_str(&format!("{files} arquivos também mudam em outras cópias. "));
        }
        hint.push_str("Abrir alterações.");
        let label = if names.is_empty() { "Arquivos em comum" } else { "Pasta compartilhada" };
        let bad = !shared.is_empty()
            || clashes.is_some_and(|c| c.values().flatten().any(|c| c.level.hot()));
        Some(
            chip("aviso-escrita", false)
                .debug_selector(|| "aviso-escrita".into())
                .text_color(if bad { coral() } else { faint() })
                .child(Icon::new(Lucide::TriangleAlert).size(px(12.)))
                .child(label)
                .tooltip(tip(hint))
                .on_click(cx.listener(|this, _, window, cx| {
                    if !this.changes_open {
                        this.toggle_changes(window, cx);
                    }
                }))
                .into_any_element(),
        )
    }

    fn sides(&self) -> Vec<Side<'_>> {
        self.tasks
            .iter()
            .filter_map(|t| {
                Some(Side {
                    task: t.id,
                    project: t.project_id,
                    dir: self.radar.dirs.get(&t.id).unwrap_or(&t.dir),
                    base: t.base_commit.as_deref(),
                    files: self.radar.files.get(&t.id)?,
                    spans: self.radar.read.get(&t.id).map(|r| &r.0),
                    prints: self.radar.read.get(&t.id).map(|r| &r.1),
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
        if changed || reread {
            // Até a nova leitura chegar, o conteúdo anterior não prova igualdade nem
            // sobreposição dos trechos atuais. Invalida também a resposta em trânsito.
            self.radar.read.remove(&id);
            self.radar.asking.remove(&id);
        }
        self.recompute_clashes(cx);
        if changed || reread {
            self.read_joined(cx);
        }
        for (task, paths) in wanted {
            let fresh = task == id && (changed || reread);
            let read = self.radar.read.get(&task);
            let missing = paths.iter().any(|p| read.is_none_or(|r| !r.0.contains_key(p)));
            if fresh || (missing && !self.radar.asking.contains_key(&task)) {
                self.read_content(task, paths, cx);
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

    fn read_content(&mut self, id: i64, paths: Vec<String>, cx: &mut Context<Self>) {
        let Some(task) = self.task(id) else { return };
        let (dir, base) = (task.dir.clone(), task.base_commit.clone());
        self.radar.sent += 1;
        let ticket = self.radar.sent;
        self.radar.asking.insert(id, ticket);
        let work = cx.background_spawn(async move {
            // Na pasta do projeto não há base: só o conteúdo se compara.
            let mut spans = match base {
                Some(base) => conflict::parse_spans(&git::bare_diff(&dir, &base, &paths)?),
                None => Spans::new(),
            };
            let prints = git::fingerprints(&dir, &paths);
            // Quem não tem trecho (só o modo mudou) não deve ser pedido de novo.
            for path in paths {
                spans.entry(path).or_default();
            }
            anyhow::Ok((spans, prints))
        });
        cx.spawn(async move |this, cx| {
            let read = work.await;
            this.update(cx, |this, cx| {
                if this.radar.asking.get(&id) != Some(&ticket) {
                    return;
                }
                this.radar.asking.remove(&id);
                // Sem o conteúdo, o aviso fica no nível do caminho.
                match read {
                    Ok(read) => this.radar.read.insert(id, read),
                    Err(_) => this.radar.read.remove(&id),
                };
                this.recompute_clashes(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn forget_files(&mut self, id: i64, cx: &mut Context<Self>) {
        self.radar.dirs.remove(&id);
        self.radar.files.remove(&id);
        self.radar.read.remove(&id);
        self.radar.asking.remove(&id);
        self.radar.joined.retain(|(a, b), _| *a != id && *b != id);
        self.recompute_clashes(cx);
    }

    fn title_of(&self, id: i64) -> String {
        self.task(id).map(|t| t.title.clone()).unwrap_or_default()
    }

    /// O sinal na linha da barra lateral.
    pub fn render_clash_mark(
        &self,
        id: i64,
        place: &'static str,
        cx: &gpui::App,
    ) -> Option<AnyElement> {
        let shared = self.shared_with(id, cx);
        let clashes = self.radar.found.get(&id);
        if shared.is_empty() && clashes.is_none_or(|c| c.is_empty()) {
            return None;
        }
        // Cada frase conta só os arquivos do nível que afirma.
        let mut others: BTreeMap<(Level, i64), usize> = BTreeMap::new();
        for c in clashes.into_iter().flat_map(|c| c.values()).flatten() {
            *others.entry((c.level, c.other)).or_default() += 1;
        }
        let bad = !shared.is_empty() || others.keys().any(|(level, _)| level.hot());
        let mut lines: Vec<String> = others
            .iter()
            .map(|((level, other), n)| {
                let files = if *n == 1 { "1 arquivo".into() } else { format!("{n} arquivos") };
                let what = match level {
                    Level::Lines => "mesmos trechos que",
                    Level::Whole => "arquivo inteiro em jogo com",
                    Level::Unknown => "mesmo caminho em",
                    Level::Apart => "outras linhas em",
                    Level::Same => "mesmo conteúdo em",
                };
                format!("{files}: {what} {}", self.title_of(*other))
            })
            .collect();
        if !shared.is_empty() {
            lines.insert(
                0,
                format!(
                    "Pasta compartilhada com {}",
                    shared.iter().map(|t| self.title_of(*t)).collect::<Vec<_>>().join(", ")
                ),
            );
        }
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
        let bad = first.level.hot();
        let prefix = match first.level {
            Level::Lines => "mesmo trecho em",
            Level::Whole => "arquivo inteiro em",
            Level::Unknown => "mesmo caminho em",
            Level::Apart => "outras linhas em",
            Level::Same => "mesmo conteúdo em",
        };
        let more = clashes.len() - 1;
        let label = format!("{prefix} {}", self.title_of(first.other));
        // Uma frase por nível: o que vale para um não se diz dos outros.
        let mut hint = String::new();
        for group in clashes.chunk_by(|a, b| a.level == b.level) {
            let explain = match group[0].level {
                Level::Lines => "Os trechos se sobrepõem com",
                Level::Whole => {
                    "Criado, apagado, renomeado ou binário, o arquivo inteiro está em jogo com"
                }
                Level::Unknown => "Só dá para dizer que o caminho é o mesmo em",
                Level::Apart => "O arquivo muda, em linhas separadas, em",
                Level::Same => "O conteúdo é o mesmo em",
            };
            let all: Vec<String> = group.iter().map(|c| self.title_of(c.other)).collect();
            hint += &format!("{explain} {}. ", all.join(", "));
        }
        let hint: SharedString = format!("{hint}Clique para ir até lá.").into();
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

#[cfg(test)]
mod tests {
    use super::super::shell_tests::{repo, run_git, Home, Window as TestWindow};
    use super::*;
    use crate::{harness, store::Task};
    use gpui::TestAppContext;

    fn update<R>(
        w: &mut TestWindow,
        f: impl FnOnce(&mut Workspace, &mut gpui::Window, &mut Context<Workspace>) -> R,
    ) -> R {
        let ws = w.ws.clone();
        w.cx.update(|window, cx| ws.update(cx, |ws, cx| f(ws, window, cx)))
    }

    fn wait(w: &mut TestWindow, done: impl Fn(&Workspace, &gpui::App) -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            w.cx.run_until_parked();
            if w.read(&done) {
                return;
            }
            assert!(Instant::now() < until, "o aviso não mudou");
            w.cx.executor().advance_clock(Duration::from_millis(100));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[gpui::test]
    fn shared_shell_warning_survives_hidden_panels_and_leaves_with_archive(
        cx: &mut TestAppContext,
    ) {
        let home = Home::new();
        let project = home.folder("sem-git");
        let alias = home.root.join("alias");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        home.task(&project, &project, harness::TERMINAL);
        home.task(&project, &alias, harness::TERMINAL);
        let mut w = home.open(cx);
        update(&mut w, |ws, window, cx| {
            ws.select_task(1, window, cx);
            ws.select_task(2, window, cx);
            ws.sidebar_open = false;
            ws.changes_open = false;
            window.activate_window();
            ws.refresh_radar(cx);
        });
        wait(&mut w, |ws, cx| ws.shared_with(2, cx) == [1]);
        w.cx.run_until_parked();
        assert!(w.cx.debug_bounds("aviso-escrita").is_some());
        // Mais uma aba na mesma tarefa não cria outro aviso nem outro escritor.
        w.keys("ctrl-shift-t");
        assert_eq!(w.read(|ws, cx| ws.shared_with(2, cx)), [1]);
        w.click("aviso-escrita");
        assert!(w.read(|ws, _| ws.changes_open));
        update(&mut w, |ws, window, cx| ws.archive(1, window, cx));
        assert!(w.read(|ws, cx| ws.shared_with(2, cx).is_empty()));
        w.cx.run_until_parked();
        assert!(w.cx.debug_bounds("aviso-escrita").is_none());
        update(&mut w, |ws, window, cx| ws.restore(1, window, cx));
        wait(&mut w, |ws, cx| ws.shared_with(2, cx) == [1]);
    }

    #[gpui::test]
    fn existing_warning_is_refreshed_without_the_changes_panel(cx: &mut TestAppContext) {
        let home = Home::new();
        let project = home.folder("loja");
        repo(&project);
        std::fs::write(project.join("a"), "base\n").unwrap();
        run_git(&project, &["add", "a"]);
        run_git(
            &project,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "base",
            ],
        );
        let base = git::head_commit(&project).unwrap();
        let trees = ["um", "dois"]
            .map(|n| git::create_worktree_at(&project, n, base.clone()).unwrap().path);
        let store = home.store();
        let p = store.add_project("loja", &project).unwrap();
        for (i, dir) in trees.iter().enumerate() {
            std::fs::write(dir.join("a"), format!("mudou {i}\n")).unwrap();
            let mut task = Task {
                id: 0,
                project_id: p.id,
                title: format!("cópia {i}"),
                harness: harness::TERMINAL.into(),
                model: None,
                dir: dir.clone(),
                branch: Some(format!("enxame/{i}")),
                base_commit: Some(base.clone()),
            };
            store.add_task(&mut task).unwrap();
        }
        let mut w = home.open(cx);
        update(&mut w, |ws, window, cx| {
            ws.select_task(1, window, cx);
            ws.changes_open = false;
            window.activate_window();
            ws.refresh_totals(1, cx);
            ws.refresh_totals(2, cx);
        });
        wait(&mut w, |ws, _| ws.radar.found.contains_key(&1) && !ws.radar.polling);
        std::fs::write(trees[1].join("a"), "base\n").unwrap();
        // A mesma releitura periódica, sem esperar dez segundos de relógio real.
        update(&mut w, |ws, _, cx| {
            ws.radar.polled = None;
            ws.refresh_radar(cx);
        });
        wait(&mut w, |ws, _| !ws.radar.found.contains_key(&1));
        assert!(!w.read(|ws, _| ws.changes_open));
        assert!(w.read(|ws, _| ws.archive.list.is_empty()));
    }
}
