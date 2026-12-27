//! Atende os pedidos que os terminais fazem pelo controle externo.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::Context as _;
use gpui::{div, prelude::*, px, AnyElement, App, Context, SystemNotification, Window};

use super::{theme::*, widgets::*, workspace::*};
use crate::{
    control::{mailbox, rules, Changed, Neighbor, Reply, Request, FOLDER_ENV, PASS_ENV},
    flow::work,
    git,
    harness::{self, Start},
    store::Task,
    term::Launch,
};

const ROUND: Duration = Duration::from_millis(300);
const MAX_LINES: usize = 400;

/// De qual terminal veio o pedido e onde responder.
#[derive(Clone, Debug, PartialEq)]
struct Origin {
    seat: Seat,
    id: String,
}

/// Um terminal enquanto está aberto. O número sozinho não basta: o de um terminal removido
/// passa ao próximo, e a senha não.
#[derive(Clone, Debug, PartialEq)]
struct Seat {
    task: i64,
    project: i64,
    dir: PathBuf,
    pass: String,
}

impl Origin {
    fn reply(&self, reply: Reply) {
        if let Err(e) = mailbox::reply(&self.seat.dir, self.seat.task, &self.id, &reply) {
            eprintln!("enxame: não respondi ao terminal {}: {e:#}", self.seat.task);
        }
    }
}

/// Um agente quer abrir outro. Espera a pessoa.
#[derive(Clone)]
struct OpenAsk {
    from: Origin,
    harness: String,
    model: Option<String>,
    title: String,
    prompt: String,
    isolate: bool,
}

#[derive(Default)]
pub struct Control {
    seats: Vec<Seat>,
    sent: rules::Sent,
    asks: Vec<OpenAsk>,
    /// Quem tem um pedido sendo preparado, ou um terminal aceito ainda sendo criado: até
    /// ele existir, o limite não o conta.
    checking: Vec<i64>,
}

impl Workspace {
    pub fn start_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(ROUND).await;
            let Ok(seats) = this.update(cx, |this, cx| {
                let terminals = &this.terminals;
                this.control.seats.retain(|s| terminals.contains_key(&s.task));
                this.drop_dead_asks(cx);
                this.control.seats.clone()
            }) else {
                break;
            };
            if seats.is_empty() {
                continue;
            }
            let found = cx
                .background_spawn(async move {
                    let mut out = vec![];
                    for seat in seats {
                        for (id, request) in mailbox::take(&seat.dir, seat.task, &seat.pass) {
                            out.push((Origin { seat: seat.clone(), id }, request));
                        }
                    }
                    out
                })
                .await;
            if found.is_empty() {
                continue;
            }
            let alive = this.update_in(cx, |this, window, cx| {
                for (from, request) in found {
                    match request {
                        Ok(r) => this.serve(from, r, window, cx),
                        Err(e) => from.reply(Reply::Refused(format!("{e:#}"))),
                    }
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
    }

    /// Diz ao programa por onde falar com o app. Sem isso o terminal abre do mesmo jeito.
    pub fn give_control(&mut self, task: i64, launch: &mut Launch) {
        // Nenhum terminal aberto: o que sobrou com este número era de outro.
        if !self.terminals.contains_key(&task) {
            self.control.seats.retain(|s| s.task != task);
        }
        match self.seat(task, &launch.cwd) {
            Ok((folder, pass)) => {
                launch.env.push((FOLDER_ENV.into(), folder.to_string_lossy().into_owned()));
                launch.env.push((PASS_ENV.into(), pass));
                if let Some(path) = &mut launch.path_env {
                    reach_this_app(path);
                }
            }
            Err(e) => eprintln!("enxame: terminal {task} sem controle externo: {e:#}"),
        }
    }

    /// As abas de um terminal na mesma pasta dividem o lugar.
    fn seat(&mut self, task: i64, dir: &Path) -> anyhow::Result<(PathBuf, String)> {
        let folder = mailbox::prepare(dir, task)?;
        let project = self.task(task).map(|t| t.project_id).context("terminal fora da lista")?;
        let known = self.control.seats.iter().find(|s| s.task == task && s.dir == dir);
        if let Some(seat) = known {
            return Ok((folder, seat.pass.clone()));
        }
        let pass = mailbox::new_pass()?;
        self.control.seats.push(Seat { task, project, dir: dir.into(), pass: pass.clone() });
        Ok((folder, pass))
    }

    /// O terminal continua aberto, e é o mesmo: não outro que herdou o número.
    fn still_there(&self, seat: &Seat) -> bool {
        self.terminals.contains_key(&seat.task)
            && self.control.seats.contains(seat)
            && self.task(seat.task).is_some_and(|t| t.project_id == seat.project)
    }

    fn drop_dead_asks(&mut self, cx: &mut Context<Self>) {
        let before = self.control.asks.len();
        let asks = std::mem::take(&mut self.control.asks);
        self.control.asks = asks.into_iter().filter(|a| self.still_there(&a.from.seat)).collect();
        if self.control.asks.len() != before {
            cx.notify();
        }
    }

    fn serve(
        &mut self,
        from: Origin,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.answer(&from, request, window, cx) {
            Ok(Some(reply)) => from.reply(reply),
            Ok(None) => {}
            Err(why) => from.reply(Reply::Refused(why)),
        }
    }

    /// `None`: a resposta vem depois.
    fn answer(
        &mut self,
        from: &Origin,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Option<Reply>, String> {
        let caller = self.task(from.seat.task).filter(|_| self.still_there(&from.seat)).cloned();
        let caller = caller.ok_or("Este terminal não está mais aberto.")?;
        Ok(Some(match request {
            Request::List => Reply::Terminals(
                self.tasks
                    .iter()
                    .filter(|t| t.project_id == caller.project_id)
                    .map(|t| Neighbor {
                        id: t.id,
                        title: rules::line(&t.title),
                        agent: self.harness(&self.shown_harness(t)).name,
                        state: self.control_state(t.id, cx),
                        own: t.id == caller.id,
                    })
                    .collect(),
            ),
            Request::Read { terminal, lines } => {
                let target = self.neighbor(&caller, terminal)?;
                let text = self.last_text(terminal, lines.clamp(1, MAX_LINES), cx);
                Reply::Text {
                    title: rules::line(&target.title),
                    text: text.ok_or("O terminal está fechado, não há texto para ler.")?,
                }
            }
            Request::Changes { terminal } => {
                let target = self.neighbor(&caller, terminal)?;
                let from = from.clone();
                cx.background_spawn(async move {
                    from.reply(match read_changes(&target) {
                        Ok(files) => Reply::Changes(files.into_iter().map(changed).collect()),
                        Err(e) => Reply::Refused(format!("{e:#}")),
                    })
                })
                .detach();
                return Ok(None);
            }
            Request::State { terminal } => {
                self.other(&caller, terminal)?;
                Reply::State(self.control_state(terminal, cx))
            }
            Request::Send { terminal, text } => {
                self.other(&caller, terminal)?;
                if !self.takes_queue(terminal) {
                    return Err("Aquele terminal não é de um agente, então não tem fila.".into());
                }
                let text = rules::check_text(&text)?;
                let text = rules::sign(&caller.title, caller.id, &text);
                if let Some((position, paused)) = self.already_queued(terminal, &text, cx) {
                    return Ok(Some(Reply::Queued { position, paused }));
                }
                let now = Instant::now();
                self.control.sent.check(caller.id, self.waiting_in_queue(terminal), now)?;
                let (position, paused) = self
                    .enqueue(terminal, text, cx)
                    .map_err(|e| format!("Não gravei o pedido: {e:#}"))?;
                self.control.sent.count(caller.id, now);
                cx.notify();
                Reply::Queued { position, paused }
            }
            Request::Board => Reply::Said(self.read_board(&caller)?.summary(caller.id)),
            Request::Card(ask) => Reply::Said(self.answer_card(&caller, ask, cx)?),
            Request::Open { agent, model, name, prompt } => {
                let (harness, model) = self.may_open(&caller, agent, model)?;
                let prompt = rules::check_text(&prompt)?;
                let agent_name = self.harness(&harness).name;
                let name = rules::line(&name.unwrap_or_default());
                let title = task_title(&name, &prompt, &agent_name);
                let path = self.project(caller.project_id).ok_or("O projeto saiu da lista.")?;
                let path = path.path.clone();
                let from = from.clone();
                self.control.checking.push(caller.id);
                let work = cx.background_spawn(async move { git::head_commit(&path).is_ok() });
                cx.spawn_in(window, async move |this, cx| {
                    let isolate = work.await;
                    this.update_in(cx, |this, window, cx| {
                        this.control.checking.retain(|id| *id != from.seat.task);
                        this.ask_to_open(
                            OpenAsk { from, harness, model, title, prompt, isolate },
                            window,
                            cx,
                        );
                    })
                    .ok();
                })
                .detach();
                Reply::Pending
            }
        }))
    }

    /// Só o mesmo projeto existe para quem pede.
    fn neighbor(&self, caller: &Task, id: i64) -> Result<Task, String> {
        self.task(id)
            .filter(|t| t.project_id == caller.project_id)
            .cloned()
            .ok_or_else(|| format!("Não há terminal {id} neste projeto. Veja com: enxame listar"))
    }

    fn other(&self, caller: &Task, id: i64) -> Result<Task, String> {
        match self.neighbor(caller, id)? {
            t if t.id == caller.id => Err("Esse é o seu próprio terminal.".into()),
            t => Ok(t),
        }
    }

    fn last_text(&self, task: i64, lines: usize, cx: &App) -> Option<String> {
        let tabs = &self.terminals.get(&task)?.tabs;
        // Num fluxo, a etapa aberta por último.
        let tab = tabs.iter().find(|t| t.agent).or(tabs.iter().rev().find(|t| t.step.is_some()))?;
        Some(work::tail(&tab.view.read(cx).text(lines), lines))
    }

    fn may_open(
        &self,
        caller: &Task,
        agent: Option<String>,
        model: Option<String>,
    ) -> Result<(String, Option<String>), String> {
        let read = |e: anyhow::Error| format!("Não li os dados do Enxame: {e:#}");
        if self.store.was_opened_by_agent(caller.id).map_err(read)? {
            return Err("Este terminal foi aberto por um agente, então não abre outros.".into());
        }
        if self.control.checking.contains(&caller.id)
            || self.control.asks.iter().any(|a| a.from.seat.task == caller.id)
        {
            return Err("O seu pedido anterior de abrir um agente ainda não terminou.".into());
        }
        if self.store.opened_count(caller.id).map_err(read)? >= rules::MAX_OPENED {
            return Err(format!(
                "Este terminal já abriu {}. A pessoa precisa arquivar ou remover algum.",
                rules::MAX_OPENED
            ));
        }
        let known = || {
            let ids = self.harnesses.iter().filter(|h| self.is_installed(&h.id));
            ids.map(|h| h.id.as_str()).collect::<Vec<_>>().join(", ")
        };
        let id = agent.unwrap_or_else(|| caller.harness.clone());
        if id == harness::TERMINAL || id == harness::FLOW {
            return Err(format!("Escolha o agente com --agente: {}.", known()));
        }
        let found = self.harnesses.iter().find(|h| h.id == id).filter(|h| self.is_installed(&h.id));
        let found = found.ok_or_else(|| format!("Não há agente “{id}” aqui. Há: {}.", known()))?;
        let model = model.map(|m| rules::line(&m)).filter(|m| !m.is_empty());
        if model.as_ref().is_some_and(|m| m.starts_with('-')) {
            return Err("O nome do modelo não pode começar com “-”.".into());
        }
        if model.is_some() && !found.takes_model() {
            return Err(format!("{} não aceita escolher o modelo por aqui.", found.name));
        }
        Ok((found.id.clone(), model))
    }

    fn ask_to_open(&mut self, ask: OpenAsk, window: &mut Window, cx: &mut Context<Self>) {
        if !self.still_there(&ask.from.seat) {
            return;
        }
        let Some(caller) = self.task(ask.from.seat.task) else { return };
        if !window.is_window_active() {
            cx.show_system_notification(SystemNotification {
                tag: format!("tarefa-{}", caller.id).into(),
                title: caller.title.clone().into(),
                body: "Quer abrir outro agente e espera a sua confirmação.".into(),
                actions: vec![],
            });
            window.request_attention();
        }
        self.control.asks.push(ask);
        cx.notify();
    }

    fn decide_open(
        &mut self,
        from: &Origin,
        accept: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.control.asks.iter().position(|a| a.from == *from) else { return };
        let ask = self.control.asks.remove(at);
        // O foco estava no botão que vai sumir.
        self.focus_terminal(window, cx);
        cx.notify();
        if !accept {
            ask.from.reply(Reply::Refused("A pessoa recusou.".into()));
            return;
        }
        let caller =
            self.task(ask.from.seat.task).filter(|_| self.still_there(&ask.from.seat)).cloned();
        let (Some(caller), Some(project)) = (caller, self.project(ask.from.seat.project).cloned())
        else {
            self.say("O terminal que pediu não está mais aberto. Nada foi criado.", false, cx);
            return;
        };
        self.control.checking.push(caller.id);
        let (root, title, isolate) = (project.path.clone(), ask.title.clone(), ask.isolate);
        let work = cx.background_spawn(async move {
            isolate.then(|| git::create_worktree(&project.path, &title)).transpose()
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = work.await;
            this.update_in(cx, |this, window, cx| {
                this.control.checking.retain(|id| *id != caller.id);
                let reply = match made.and_then(|tree| this.save_opened(&caller, &ask, &root, tree))
                {
                    Ok(id) => {
                        let prompt = rules::sign(&caller.title, caller.id, &ask.prompt);
                        let start = Start::New { prompt: &prompt, model: ask.model.as_deref() };
                        this.start_agent(id, start, window, cx);
                        if this.terminals.contains_key(&id) {
                            Reply::Opened { terminal: id }
                        } else {
                            Reply::Refused(format!(
                                "Criei o terminal {id}, mas o agente não abriu."
                            ))
                        }
                    }
                    Err(e) => {
                        let text = format!("Não consegui criar o terminal: {e:#}");
                        this.say(text.clone(), true, cx);
                        Reply::Refused(text)
                    }
                };
                ask.from.reply(reply);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save_opened(
        &mut self,
        caller: &Task,
        ask: &OpenAsk,
        root: &Path,
        tree: Option<git::Worktree>,
    ) -> anyhow::Result<i64> {
        let mut task = Task {
            id: 0,
            project_id: caller.project_id,
            title: ask.title.clone(),
            harness: ask.harness.clone(),
            model: ask.model.clone(),
            dir: tree.as_ref().map_or(root.to_path_buf(), |t| t.path.clone()),
            branch: tree.as_ref().map(|t| t.branch.clone()),
            base_commit: tree.map(|t| t.base_commit),
        };
        let saved =
            self.store.add_task(&mut task).and_then(|_| self.store.note_opened(task.id, caller.id));
        if let Err(e) = saved {
            // Sem a marca, o terminal novo poderia abrir outros.
            if task.id != 0 {
                self.store.remove_task(task.id).ok();
            }
            if let Some(branch) = &task.branch {
                git::undo_worktree(root, &task.dir, branch);
            }
            return Err(e);
        }
        let id = task.id;
        self.tasks.push(task);
        Ok(id)
    }

    /// Não é uma janela que toma o teclado: um Enter digitado no terminal confirmaria.
    pub fn render_open_ask(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ask = self.control.asks.iter().find(|a| self.still_there(&a.from.seat))?;
        let caller = self.task(ask.from.seat.task)?;
        let harness = self.harness(&ask.harness);
        let mut what = harness.name.clone();
        if let Some(model) = &ask.model {
            what.push_str(&format!(" ({model})"));
        }
        what.push_str(if ask.isolate {
            ", numa cópia própria do projeto"
        } else {
            ", na pasta do projeto, sem cópia"
        });
        let (yes, no) = (ask.from.clone(), ask.from.clone());
        Some(
            div()
                .id("pedido-de-abrir")
                .absolute()
                // Em cima: embaixo ficam a fila e onde a pessoa digita.
                .top(px(56.))
                .right(px(20.))
                .w(px(400.))
                .occlude()
                .p(px(16.))
                .rounded(px(10.))
                .border_1()
                .border_color(line_strong())
                .bg(raised())
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(10.))
                .text_size(px(13.))
                .line_height(px(19.))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(format!("“{}” quer abrir outro agente", caller.title)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(harness_tile(&harness, 22.))
                        .child(div().min_w_0().text_color(muted()).child(what)),
                )
                .child(
                    div()
                        .id("pedido-de-abrir-texto")
                        .max_h(px(180.))
                        .overflow_y_scroll()
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(base())
                        .child(ask.prompt.clone()),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(quiet(
                            "recusar-abrir",
                            "Recusar",
                            cx.listener(move |t, _, w, cx| t.decide_open(&no, false, w, cx)),
                        ))
                        .child(primary(
                            "aceitar-abrir",
                            "Abrir agente",
                            cx.listener(move |t, _, w, cx| t.decide_open(&yes, true, w, cx)),
                        )),
                )
                .into_any_element(),
        )
    }
}

fn changed(f: git::FileChange) -> Changed {
    let mark = change_mark(f.kind).0.into();
    Changed { path: f.path, mark, added: f.added, removed: f.removed }
}

/// `enxame` no terminal tem de ser este app, e não outra versão instalada.
fn reach_this_app(path: &mut String) {
    let Ok(exe) = std::env::current_exe() else { return };
    let found = harness::find_program("enxame", path).and_then(|p| p.canonicalize().ok());
    if found.as_ref() != Some(&exe) && exe.exists() {
        if let Some(dir) = exe.parent() {
            *path = format!("{}:{path}", dir.display());
        }
    }
}
