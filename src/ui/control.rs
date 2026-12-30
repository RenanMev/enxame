//! Atende os pedidos que os terminais fazem pelo controle externo.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::Context as _;
use gpui::{div, prelude::*, px, AnyElement, App, Context, SystemNotification, Window};

use super::{theme::*, widgets::*, workspace::*};
use crate::{
    control::{
        mailbox, observe, rules, Changed, Neighbor, Reply, Request, State, FOLDER_ENV, PASS_ENV,
    },
    flow::{
        engine::{Place, Progress, Run},
        model::Kind,
        work,
    },
    git,
    harness::{self, Start},
    kanban,
    store::{SavedFlow, Task},
    sys,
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

/// Um agente quer abrir um ajudante. Espera a pessoa, se ela ainda não deixou.
#[derive(Clone)]
struct OpenAsk {
    from: Origin,
    title: String,
    /// O que o ajudante vai receber, como a pessoa o lê.
    prompt: String,
    want: Want,
}

#[derive(Clone)]
enum Want {
    Agent {
        harness: String,
        model: Option<String>,
    },
    /// Um fluxo faz a tarefa deste número no quadro.
    Flow {
        number: i64,
        flow: i64,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Decision {
    Refuse,
    Once,
    /// Este terminal pode abrir ajudantes sem perguntar, até fechar ou a pessoa cancelar.
    Always,
}

#[derive(Default)]
pub struct Control {
    seats: Vec<Seat>,
    observed: Vec<observe::Instance>,
    sent: rules::Sent,
    asks: Vec<OpenAsk>,
    /// Quem tem um pedido sendo preparado, ou um terminal aceito ainda sendo criado: até
    /// ele existir, o limite não o conta.
    checking: Vec<i64>,
    /// Os passes de quem a pessoa deixou abrir ajudantes. Não são gravados: valem enquanto
    /// o terminal estiver aberto.
    pilots: Vec<String>,
}

impl Workspace {
    pub fn start_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(ROUND).await;
            let Ok(seats) = this.update(cx, |this, cx| {
                let terminals = &this.terminals;
                this.control.seats.retain(|s| terminals.contains_key(&s.task));
                let seats = &this.control.seats;
                this.control.pilots.retain(|p| seats.iter().any(|s| s.pass == *p));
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
                    let mut events = vec![];
                    for seat in seats {
                        events.push((
                            seat.task,
                            seat.dir.clone(),
                            observe::receive(&seat.dir, seat.task),
                        ));
                        for (id, request) in mailbox::take(&seat.dir, seat.task, &seat.pass) {
                            out.push((Origin { seat: seat.clone(), id }, request));
                        }
                    }
                    (out, events)
                })
                .await;
            if found.0.is_empty() && found.1.iter().all(|(_, _, signals)| signals.is_empty()) {
                continue;
            }
            let alive = this.update_in(cx, |this, window, cx| {
                this.apply_observations(found.1, cx);
                for (from, request) in found.0 {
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

    /// Ativa só a aba de um agente, inclusive uma etapa. Shell e teste não recebem hooks.
    pub fn observe_launch(
        &mut self,
        task: i64,
        role: &Role,
        launch: &mut Launch,
    ) -> Option<observe::Instance> {
        let h = match role {
            Role::Agent => self.harness(&self.task(task)?.harness),
            Role::Step(step, _) => {
                let def = self.runs.get(&task)?.run.flow.step(*step)?;
                if def.kind != Kind::Agent {
                    return None;
                }
                self.harness(&def.harness)
            }
            _ => return None,
        };
        let program =
            harness::find_program(&launch.program, launch.path_env.as_deref().unwrap_or(""))?;
        let exe = std::env::current_exe().ok()?;
        match harness::observe::inject(&h, &program, &self.paths.data, &exe, &mut launch.args) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(e) => {
                eprintln!("enxame: observação indisponível: {e:#}");
                return None;
            }
        }
        let pass = mailbox::new_pass().ok()?;
        launch.env.push((observe::INSTANCE_ENV.into(), pass.clone()));
        Some(observe::Instance {
            pass,
            task,
            project: self.task(task)?.project_id,
            dir: launch.cwd.clone(),
            harness: h.id,
            view: 0,
            gate: observe::Gate::default(),
        })
    }

    pub fn register_observation(&mut self, mut instance: observe::Instance, view: u64) {
        instance.view = view;
        self.control.observed.push(instance);
    }

    fn apply_observations(
        &mut self,
        found: Vec<(i64, PathBuf, Vec<(String, observe::Signal)>)>,
        cx: &mut Context<Self>,
    ) {
        let views: std::collections::HashMap<_, _> = self
            .terminals
            .values()
            .flat_map(|set| set.tabs.iter())
            .map(|tab| (tab.view.entity_id().as_u64(), tab.view.clone()))
            .collect();
        self.control.observed.retain(|i| {
            views.contains_key(&i.view)
                && self.harnesses.iter().any(|h| h.id == i.harness && h.observe.is_some())
                && self.tasks.iter().any(|t| t.id == i.task && t.project_id == i.project)
        });
        for (task, dir, signals) in found {
            let effects = observe::route(&mut self.control.observed, task, &dir, signals, |id| {
                views.get(&id).map_or(0, |v| v.read(cx).touches())
            });
            for (id, effect) in effects {
                if let Some(view) = views.get(&id) {
                    view.update(cx, |view, cx| match effect {
                        observe::Effect::Permission => view.agent_asks(cx),
                        observe::Effect::TurnEnd => view.agent_ended_turn(cx),
                    });
                }
            }
        }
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
                let state = self.control_state(terminal, cx);
                if state == State::Ready {
                    self.forget_finish(caller.id, terminal, cx);
                }
                Reply::State(state)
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
            Request::Flows => Reply::Said(self.describe_flows()),
            Request::Open { agent, model, name, prompt } => {
                self.may_help(&caller)?;
                let (harness, model) = self.may_open(&caller, agent, model)?;
                let prompt = rules::check_text(&prompt)?;
                let agent_name = self.harness(&harness).name;
                let name = rules::line(&name.unwrap_or_default());
                let title = task_title(&name, &prompt, &agent_name);
                let want = Want::Agent { harness, model };
                self.ask_to_open(OpenAsk { from: from.clone(), title, prompt, want }, window, cx);
                Reply::Pending
            }
            Request::Run { number, flow } => {
                self.may_help(&caller)?;
                let board = self.read_board(&caller)?;
                let card = board.may_run(number)?;
                let flow = self.pick_flow(card, flow)?;
                if caller.branch.is_none() {
                    return Err("Este terminal está na pasta do projeto, sem uma branch só dele \
                                para juntar os trabalhos. Peça à pessoa um terminal com cópia \
                                própria."
                        .into());
                }
                let title = task_title(&format!("#{number} {}", card.title), "", "");
                let prompt = board.flow_request(card);
                let want = Want::Flow { number, flow };
                let ask = OpenAsk { from: from.clone(), title, prompt, want };
                self.control.checking.push(caller.id);
                let dir = caller.dir.clone();
                let work = cx.background_spawn(async move { git::uncommitted_count(&dir) });
                cx.spawn_in(window, async move |this, cx| {
                    let loose = work.await;
                    this.update_in(cx, |this, window, cx| {
                        this.control.checking.retain(|id| *id != ask.from.seat.task);
                        match loose {
                            Ok(0) => this.ask_to_open(ask, window, cx),
                            Ok(n) => ask.from.reply(Reply::Refused(format!(
                                "Há {n} arquivo(s) sem commit aqui, e o fluxo parte do seu último \
                                 commit. Faça o commit e tente de novo."
                            ))),
                            Err(e) => ask.from.reply(Reply::Refused(format!("{e:#}"))),
                        }
                    })
                    .ok();
                })
                .detach();
                Reply::Pending
            }
            Request::Joined { number } => {
                let board = self.read_board(&caller)?;
                let card = board.card(number).ok_or("Não há essa tarefa no quadro.")?;
                let helper = card.task.filter(|t| self.openers.get(t) == Some(&caller.id));
                let helper = helper.and_then(|t| self.any_task(t)).ok_or_else(|| {
                    format!("A tarefa #{number} não foi feita por um ajudante deste terminal.")
                })?;
                if board.role_of(card) != Some(kanban::Role::Review) {
                    return Err(format!("A tarefa #{number} ainda não está em revisão."));
                }
                let branch = helper.branch.clone().ok_or("O ajudante não tem branch própria.")?;
                let (card, dir, theirs) = (card.id, caller.dir.clone(), helper.dir.clone());
                let from = from.clone();
                let work = cx.background_spawn(async move {
                    if theirs.is_dir() && git::uncommitted_count(&theirs)? > 0 {
                        anyhow::bail!("o ajudante deixou arquivos sem commit");
                    }
                    if !git::contains(&dir, &branch)? {
                        anyhow::bail!("ela ainda não está na sua branch. Faça: git merge {branch}");
                    }
                    Ok(())
                });
                cx.spawn(async move |this, cx| {
                    let found = work.await;
                    this.update(cx, |this, cx| {
                        let done = found.and_then(|_| this.store.note_joined(card, caller.id));
                        this.reload_board(caller.project_id, cx);
                        from.reply(match (done, this.read_board(&caller)) {
                            (Ok(()), Ok(board)) => Reply::Said(match board.free() {
                                free if free.is_empty() => {
                                    format!("Tarefa #{number} juntada. Nenhuma outra está livre.")
                                }
                                free => format!(
                                    "Tarefa #{number} juntada. Livres: {}.",
                                    kanban::numbers(&free)
                                ),
                            }),
                            (Ok(()), Err(e)) => Reply::Refused(e),
                            (Err(e), _) => {
                                Reply::Refused(format!("Não marquei a tarefa #{number}: {e:#}"))
                            }
                        });
                    })
                    .ok();
                })
                .detach();
                Reply::Pending
            }
        }))
    }

    /// Se quem pede pode ter mais um ajudante agora.
    fn may_help(&self, caller: &Task) -> Result<(), String> {
        let read = |e: anyhow::Error| format!("Não li os dados do Enxame: {e:#}");
        if self.store.was_opened_by_agent(caller.id).map_err(read)? {
            return Err("Este terminal foi aberto por um agente, então não abre outros.".into());
        }
        if self.control.checking.contains(&caller.id)
            || self.control.asks.iter().any(|a| a.from.seat.task == caller.id)
        {
            return Err("O seu pedido anterior de abrir um ajudante ainda não terminou.".into());
        }
        // Um fluxo que terminou ou foi cancelado não ocupa lugar; um agente ocupa enquanto está na lista.
        let working = |id: &i64| {
            self.task(*id).is_some()
                && self.runs.get(id).is_none_or(|l| {
                    !matches!(l.run.progress, Progress::Finished | Progress::Cancelled)
                })
        };
        let mine = self.openers.iter().filter(|(_, by)| **by == caller.id);
        if mine.filter(|(id, _)| working(id)).count() >= rules::MAX_OPENED {
            return Err(format!(
                "Este terminal já tem {} ajudantes. Espere um fluxo terminar, ou peça à pessoa para \
                 arquivar um agente.",
                rules::MAX_OPENED
            ));
        }
        Ok(())
    }

    fn agent_flows(&self) -> impl Iterator<Item = &SavedFlow> {
        self.flows.iter().filter(|f| f.flow.agents && f.flow.blocker().is_none())
    }

    fn describe_flows(&self) -> String {
        let all: Vec<_> = self
            .agent_flows()
            .map(|f| {
                let steps = f.flow.steps.iter().filter(|s| s.kind != Kind::Start);
                let names: Vec<_> = steps.map(|s| s.name.as_str()).collect();
                format!("{}: {}", rules::line(&f.flow.name), names.join(" → "))
            })
            .collect();
        if all.is_empty() {
            return "A pessoa ainda não liberou nenhum fluxo para agentes.".into();
        }
        all.join("\n")
    }

    /// O que a pessoa escolheu na tarefa; sem escolha dela, o que o agente pediu.
    fn pick_flow(&self, card: &kanban::Card, asked: Option<String>) -> Result<i64, String> {
        let known = || {
            let names: Vec<_> = self.agent_flows().map(|f| rules::line(&f.flow.name)).collect();
            if names.is_empty() {
                "nenhum".into()
            } else {
                names.join(", ")
            }
        };
        let same = |f: &&SavedFlow, name: &str| {
            rules::line(&f.flow.name).to_lowercase() == rules::line(name).to_lowercase()
        };
        let found = match (card.flow, &asked) {
            (Some(id), _) => {
                let chosen = self.agent_flows().find(|f| f.id == id).ok_or(
                    "A pessoa escolheu para esta tarefa um fluxo que agentes não podem usar agora.",
                )?;
                if asked.is_some_and(|name| !same(&chosen, &name)) {
                    return Err(format!(
                        "A pessoa escolheu o fluxo {} para esta tarefa. Execute sem --fluxo.",
                        rules::line(&chosen.flow.name)
                    ));
                }
                chosen
            }
            (None, Some(name)) => self
                .agent_flows()
                .find(|f| same(f, name))
                .ok_or_else(|| format!("Não há fluxo “{name}” para agentes. Há: {}.", known()))?,
            (None, None) => {
                return Err(format!("Escolha o fluxo com --fluxo. Há: {}.", known()));
            }
        };
        if let Some(why) = found.flow.rival_loop(|id| self.harness(id)) {
            return Err(why);
        }
        let steps = found.flow.steps.iter();
        let missing = steps
            .filter(|s| matches!(s.kind, Kind::Agent | Kind::Join))
            .find(|s| !self.is_installed(&s.harness));
        match missing {
            Some(s) => Err(format!(
                "O fluxo {} usa {}, que não está instalado aqui.",
                rules::line(&found.flow.name),
                self.harness(&s.harness).name
            )),
            None => Ok(found.id),
        }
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
        if self.control.pilots.contains(&ask.from.seat.pass) {
            self.open_helper(ask, window, cx);
            return;
        }
        let Some(caller) = self.task(ask.from.seat.task) else { return };
        if !window.is_window_active() {
            cx.show_system_notification(SystemNotification {
                tag: format!("tarefa-{}", caller.id).into(),
                title: caller.title.clone().into(),
                body: "Quer abrir ajudantes e espera a sua confirmação.".into(),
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
        decision: Decision,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.control.asks.iter().position(|a| a.from == *from) else { return };
        let ask = self.control.asks.remove(at);
        // O foco estava no botão que vai sumir.
        self.focus_terminal(window, cx);
        cx.notify();
        if decision == Decision::Refuse {
            ask.from.reply(Reply::Refused("A pessoa recusou.".into()));
            return;
        }
        if !self.still_there(&ask.from.seat) {
            self.say("O terminal que pediu não está mais aberto. Nada foi criado.", false, cx);
            return;
        }
        if decision == Decision::Always {
            self.control.pilots.push(ask.from.seat.pass.clone());
        }
        self.open_helper(ask, window, cx);
    }

    fn finish_text(&self, helper: i64) -> Option<String> {
        let title = &self.task(helper)?.title;
        let text =
            "O fluxo que você mandou executar terminou. Leia a tarefa no quadro e continue de \
                    onde parou.";
        Some(rules::sign(title, helper, text))
    }

    /// Quem parou para esperar a pessoa não fica olhando: o fim do fluxo o chama de volta.
    pub fn wake_pilot(&mut self, helper: i64, cx: &mut Context<Self>) {
        let Some(pilot) = self.openers.get(&helper).copied().filter(|p| self.takes_queue(*p))
        else {
            return;
        };
        let Some(text) = self.finish_text(helper) else { return };
        if let Err(e) = self.enqueue(pilot, text, cx) {
            self.say(format!("Não avisei quem abriu este fluxo: {e:#}"), true, cx);
        }
        cx.notify();
    }

    /// Ele acabou de ver que o fluxo terminou: o aviso só gastaria uma vez à toa.
    fn forget_finish(&mut self, pilot: i64, helper: i64, cx: &mut Context<Self>) {
        if self.openers.get(&helper) != Some(&pilot) {
            return;
        }
        if let Some(text) = self.finish_text(helper) {
            self.drop_queued(pilot, &text, cx);
        }
    }

    pub fn is_pilot(&self, task: i64) -> bool {
        let mut seats = self.control.seats.iter().filter(|s| s.task == task);
        seats.any(|s| self.control.pilots.contains(&s.pass))
    }

    /// Os ajudantes que já estão abertos continuam; os próximos voltam a perguntar.
    pub fn stop_pilot(&mut self, task: i64, cx: &mut Context<Self>) {
        let seats = self.control.seats.iter().filter(|s| s.task == task);
        let passes: Vec<_> = seats.map(|s| s.pass.clone()).collect();
        self.control.pilots.retain(|p| !passes.contains(p));
        self.say("Ele volta a pedir a sua confirmação para abrir ajudantes.", false, cx);
        cx.notify();
    }

    pub fn load_openers(&mut self) {
        match self.store.openers() {
            Ok(found) => self.openers = found,
            Err(e) => eprintln!("enxame: não li quem abriu os terminais: {e:#}"),
        }
    }

    fn open_helper(&mut self, ask: OpenAsk, window: &mut Window, cx: &mut Context<Self>) {
        let caller = self.task(ask.from.seat.task).cloned();
        let (Some(caller), Some(site)) = (caller, self.site(ask.from.seat.project)) else {
            ask.from.reply(Reply::Refused("O projeto saiu da lista.".into()));
            return;
        };
        self.control.checking.push(caller.id);
        let (title, flow) = (ask.title.clone(), matches!(ask.want, Want::Flow { .. }));
        // De quem tem cópia própria, o ajudante recebe o que já está em commit nela.
        let start = if caller.branch.is_some() { caller.dir.clone() } else { site.repo.clone() };
        let undo = site.clone();
        let work = cx.background_spawn(async move {
            if flow {
                return site.root_from(&title, &start).map(Some);
            }
            // Um projeto sem git, ou sem nenhum commit, não tem de onde tirar uma cópia.
            let Ok(commit) = git::head_commit(&start) else { return Ok(None) };
            let tree = git::create_worktree_at(&site.repo, &title, commit)?;
            Ok(Some(Place { dir: tree.path, branch: tree.branch, base: tree.base_commit }))
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = work.await;
            let place = made.as_ref().ok().cloned().flatten();
            let from = ask.from.clone();
            let served = this.update_in(cx, |this, window, cx| {
                this.control.checking.retain(|id| *id != caller.id);
                let opened = made.and_then(|place| {
                    // Preparar a cópia pode demorar: muita coisa muda nesse tempo.
                    if !this.still_there(&ask.from.seat) {
                        anyhow::bail!("o terminal que pediu foi fechado");
                    }
                    match &ask.want {
                        Want::Agent { harness, model } => {
                            let task = Task {
                                id: 0,
                                project_id: caller.project_id,
                                title: ask.title.clone(),
                                harness: harness.clone(),
                                model: model.clone(),
                                dir: place.as_ref().map_or(undo.repo.clone(), |p| p.dir.clone()),
                                branch: place.as_ref().map(|p| p.branch.clone()),
                                base_commit: place.map(|p| p.base),
                            };
                            let id = this.save_helper(task, caller.id)?;
                            let prompt = rules::sign(&caller.title, caller.id, &ask.prompt);
                            let start = Start::New { prompt: &prompt, model: model.as_deref() };
                            this.start_agent(id, start, window, cx);
                            Ok(id)
                        }
                        Want::Flow { number, flow } => {
                            let place = place.context("faltou a cópia do projeto")?;
                            this.run_card(&caller, *number, *flow, &ask.title, place, window, cx)
                        }
                    }
                });
                let reply = match opened {
                    Ok(id) if this.terminals.contains_key(&id) || this.runs.contains_key(&id) => {
                        Reply::Opened { terminal: id }
                    }
                    Ok(id) => {
                        Reply::Refused(format!("Criei o terminal {id}, mas o agente não abriu."))
                    }
                    Err(e) => {
                        if let Some(place) = &place {
                            undo.undo([place]);
                        }
                        let text = format!("Não consegui criar o terminal: {e:#}");
                        this.say(text.clone(), true, cx);
                        Reply::Refused(text)
                    }
                };
                ask.from.reply(reply);
                cx.notify();
            });
            if served.is_err() {
                from.reply(Reply::Refused("O Enxame está fechando.".into()));
            }
        })
        .detach();
    }

    /// Grava o terminal e quem o abriu. Sem essa marca, ele poderia abrir outros.
    pub fn save_helper(&mut self, mut task: Task, opener: i64) -> anyhow::Result<i64> {
        self.store.add_task(&mut task)?;
        if let Err(e) = self.store.note_opened(task.id, opener) {
            self.store.remove_task(task.id).ok();
            return Err(e);
        }
        let id = task.id;
        self.tasks.push(task);
        self.load_openers();
        Ok(id)
    }

    /// Começa o fluxo de uma tarefa do quadro. Se algo falhar, nada fica na lista.
    #[allow(clippy::too_many_arguments)]
    fn run_card(
        &mut self,
        caller: &Task,
        number: i64,
        flow: i64,
        title: &str,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<i64> {
        let board = self.read_board(caller).map_err(anyhow::Error::msg)?;
        let card = board.may_run(number).map_err(anyhow::Error::msg)?;
        let doing = board.column_for(kanban::Role::Doing).context("falta uma coluna no quadro")?;
        let flow = self.flows.iter().find(|f| f.id == flow).context("o fluxo foi apagado")?;
        let request = board.flow_request(card);
        // O fluxo pode ter sido editado enquanto a cópia era preparada.
        let rival = || flow.flow.rival_loop(|id| self.harness(id));
        if let Some(why) = flow.flow.refuses(&request).or_else(rival) {
            anyhow::bail!(why);
        }
        let run = Run::new(flow.flow.clone(), request, place.clone());
        let task = Task {
            id: 0,
            project_id: caller.project_id,
            title: title.into(),
            harness: harness::FLOW.into(),
            model: None,
            dir: place.dir,
            branch: Some(place.branch),
            base_commit: Some(place.base),
        };
        let id = self.save_helper(task, caller.id)?;
        if let Err(e) = self.store.move_card(card.id, doing, None, Some(id)) {
            self.store.remove_task(id).ok();
            self.tasks.retain(|t| t.id != id);
            self.load_openers();
            return Err(e);
        }
        self.reload_board(caller.project_id, cx);
        self.begin_run(id, run, window, cx);
        Ok(id)
    }

    /// Não é uma janela que toma o teclado: um Enter digitado no terminal confirmaria.
    pub fn render_open_ask(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ask = self.control.asks.iter().find(|a| self.still_there(&a.from.seat))?;
        let caller = self.task(ask.from.seat.task)?;
        let (harness, what) = match &ask.want {
            Want::Agent { harness, model } => {
                let harness = self.harness(harness);
                let model = model.as_ref().map(|m| format!(" ({m})")).unwrap_or_default();
                let what = format!("Começa com {}{model}", harness.name);
                (harness, what)
            }
            Want::Flow { flow, .. } => {
                let name = self.flows.iter().find(|f| f.id == *flow).map(|f| f.flow.name.clone());
                let what = format!("Começa com o fluxo {}", name.unwrap_or_default());
                (self.harness(harness::FLOW), what)
            }
        };
        let (always, once, no) = (ask.from.clone(), ask.from.clone(), ask.from.clone());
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
                        .child(format!("Deixar “{}” abrir ajudantes?", caller.title)),
                )
                .child(div().text_color(muted()).child(format!(
                    "Até {} ao mesmo tempo neste projeto, sem perguntar de novo, até você cancelar \
                     ou fechar o terminal. As permissões continuam com você.",
                    rules::MAX_OPENED
                )))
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
                            cx.listener(move |t, _, w, cx| {
                                t.decide_open(&no, Decision::Refuse, w, cx)
                            }),
                        ))
                        .child(quiet(
                            "abrir-este",
                            "Só este",
                            cx.listener(move |t, _, w, cx| {
                                t.decide_open(&once, Decision::Once, w, cx)
                            }),
                        ))
                        .child(primary(
                            "aceitar-abrir",
                            "Deixar abrir",
                            cx.listener(move |t, _, w, cx| {
                                t.decide_open(&always, Decision::Always, w, cx)
                            }),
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
    let found = harness::find_program("enxame", path).and_then(|p| sys::canonicalize(&p).ok());
    if found.as_ref() != Some(&exe) && exe.exists() {
        if let Some(dir) = exe.parent() {
            *path = format!("{}{}{path}", dir.display(), sys::PATH_SEPARATOR);
        }
    }
}

#[cfg(test)]
mod observation_tests {
    use super::*;
    use crate::ui::shell_tests::Home;
    use crate::{
        harness::observe::Checked,
        term::{Origin as TermOrigin, Status},
    };

    #[gpui::test]
    fn signals_reach_one_tab_once_and_disabling_silences_open_tabs(cx: &mut gpui::TestAppContext) {
        let home = Home::new();
        let dir = home.folder("projeto");
        let store = home.store();
        let project = store.add_project("loja", &dir).unwrap();
        let mut task = Task {
            id: 0,
            project_id: project.id,
            title: "shell".into(),
            harness: harness::TERMINAL.into(),
            model: None,
            dir: dir.clone(),
            branch: None,
            base_commit: None,
        };
        store.add_task(&mut task).unwrap();
        let w = home.open(cx);
        let ws = w.ws.clone();
        w.cx.update(|window, cx| {
            ws.update(cx, |ws, cx| {
                for _ in 0..2 {
                    let launch = Launch {
                        program: "/bin/sh".into(),
                        args: vec!["-c".into(), "cat".into()],
                        cwd: dir.clone(),
                        path_env: Some("/bin:/usr/bin".into()),
                        env: vec![],
                        unset_env: vec![],
                    };
                    ws.open_terminal(task.id, launch, Role::Shell, window, cx).unwrap();
                }
                ws.harnesses.iter_mut().find(|h| h.id == "claude").unwrap().observe =
                    Some(Checked {
                        program: "/fake/claude".into(),
                        version: "2.1.358 (Claude Code)".into(),
                        stamp: None,
                    });
                let views: Vec<_> =
                    ws.terminals[&task.id].tabs.iter().map(|t| t.view.clone()).collect();
                assert_eq!(views.len(), 2);
                for (n, view) in views.iter().enumerate() {
                    ws.register_observation(
                        observe::Instance {
                            pass: format!("p{n}"),
                            task: task.id,
                            project: project.id,
                            dir: dir.clone(),
                            harness: "claude".into(),
                            view: 0,
                            gate: observe::Gate::default(),
                        },
                        view.entity_id().as_u64(),
                    );
                }
                let signal = |event, pass: &str| {
                    (
                        pass.into(),
                        observe::Signal {
                            event,
                            session: "session".into(),
                            turn: Some("turn".into()),
                            agent: None,
                        },
                    )
                };
                let start = signal(observe::Event::SessionStart, "p0");
                let ask = signal(observe::Event::PermissionRequest, "p0");
                ws.apply_observations(vec![(task.id, dir.clone(), vec![start, ask.clone()])], cx);
                assert_eq!(views[0].read(cx).origin(), Some(TermOrigin::Permission));
                assert_ne!(views[1].read(cx).status(), Status::NeedsReply);
                let event = views[0].read(cx).event().unwrap().id;
                ws.apply_observations(vec![(task.id, dir.clone(), vec![ask])], cx);
                assert_eq!(views[0].read(cx).event().unwrap().id, event);
                assert_eq!(views[0].read(cx).touches(), 0, "nenhum sinal responde à permissão");
                ws.harnesses.iter_mut().find(|h| h.id == "claude").unwrap().observe = None;
                ws.apply_observations(
                    vec![(task.id, dir.clone(), vec![signal(observe::Event::Stop, "p0")])],
                    cx,
                );
                assert_eq!(views[0].read(cx).origin(), Some(TermOrigin::Permission));
                assert!(ws.control.observed.is_empty());
                assert_eq!(views[0].read(cx).touches(), 0);
            })
        });
    }
}
