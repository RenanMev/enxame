//! Fluxos rodando: liga o motor aos terminais e mostra o andamento.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, Hsla, SharedString, Window,
};
use gpui_component::{
    input::{Textarea, TextareaState},
    IconName,
};

use super::{
    attention::Alert,
    board::{self, Board, Extra, Look},
    flows::zoom_controls,
    shell::still,
    theme::*,
    widgets::*,
    workspace::*,
};
use crate::{
    flow::{
        engine::{without_output, Action, Choice, Event, Progress, Reason, Run, State},
        model::{Kind, StepId},
        notice,
        recovery::{self, Check, Pending},
        work::{self, Server, Site},
    },
    git,
    harness::{self, Start},
    kanban::{self, Role as Column},
    store::Task,
    term::{self, Delivery, Launch, Status},
    waiting::{self, Item, Place},
};

/// Silêncio, sem aviso, que já conta como parado.
const SILENCE: Duration = Duration::from_secs(8);
/// Antes de colar um pedido, espera o agente parar de escrever, mas não para sempre.
const SETTLE: Duration = Duration::from_millis(1800);
const PATIENCE: Duration = Duration::from_secs(20);
/// Quanto do resumo de cada etapa vai para a anotação no quadro.
const MAX_SAID: usize = 700;
const TICK: Duration = Duration::from_millis(500);
const PORT_TICK: Duration = Duration::from_secs(1);
/// De quanto em quanto tempo o prazo gasto é gravado quando nada mais acontece.
const SAVE_CLOCK: Duration = Duration::from_secs(30);

/// Confere a porta só da tarefa de fluxo à frente, e fora da thread da interface.
pub fn watch_port(window: &mut Window, cx: &mut Context<Workspace>) -> gpui::Task<()> {
    cx.spawn_in(window, async move |this, cx| loop {
        let Ok(front) = this.update_in(cx, |this, window, _| {
            let task = this.active_task().filter(|t| this.runs.contains_key(&t.id))?;
            let shown = this.page == Page::Task && window.is_window_active();
            shown.then(|| (task.id, task.dir.clone()))
        }) else {
            break;
        };
        if let Some((task, dir)) = front {
            let work = cx.background_spawn(async move {
                work::port_of(&dir).map(|port| (task, port, work::server(&dir, port)))
            });
            let found = work.await;
            let alive = this.update(cx, |this, cx| {
                if this.port != found {
                    this.port = found;
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        }
        cx.background_executor().timer(PORT_TICK).await;
    })
}

/// Um pedido esperando a hora de ser colado no terminal.
struct Letter {
    text: String,
    force: bool,
    since: Instant,
}

pub struct LiveRun {
    pub run: Run,
    /// O quadro está à frente, em vez de um terminal.
    pub overview: bool,
    pub seen: bool,
    pub selected: Option<StepId>,
    pub board: Board,
    /// Distingue esta execução de outra que herde o número da tarefa.
    token: u64,
    /// Um campo por etapa: a resposta de uma não vai parar em outra.
    replies: HashMap<StepId, Entity<TextareaState>>,
    outbox: HashMap<StepId, Letter>,
    /// Avisos que estão sendo conferidos no git.
    checking: HashSet<(StepId, u32)>,
    asked: HashMap<StepId, Instant>,
    /// Até quando o tempo já foi contado no prazo, e quando o andamento foi gravado.
    beat: Instant,
    saved: Instant,
    /// O primeiro clique em cancelar já foi dado.
    cancelling: bool,
    /// O último chamado de cada etapa.
    calls: HashMap<StepId, term::Event>,
    deferred: Vec<Event>,
    pub return_to: Option<i64>,
    /// Quando o fluxo pausou ou terminou.
    stopped: term::Event,
    /// A pasta, o git e os processos estão sendo conferidos antes de retomar.
    looking: bool,
    /// O que a última conferência achou.
    pub pending: Vec<Pending>,
}

impl LiveRun {
    fn new(run: Run, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let replies = run
            .flow
            .steps
            .iter()
            .map(|s| {
                let field = cx.new(|cx| {
                    // Num teste, o texto só serve para uma nova hipótese, e ela é obrigatória.
                    let hint = if s.kind == Kind::Command {
                        "Nova hipótese para o agente"
                    } else {
                        "Resposta ou detalhes (opcional)"
                    };
                    TextareaState::new(window, cx).placeholder(hint)
                });
                (s.id, field)
            })
            .collect();
        let now = Instant::now();
        Self {
            // As etapas que já chamavam antes de o app fechar.
            deferred: vec![],
            return_to: None,
            calls: run.needs().map(|(id, _)| (id, term::Event::new(now))).collect(),
            stopped: term::Event::new(now),
            token: NEXT.fetch_add(1, Ordering::Relaxed),
            replies,
            seen: run.progress == Progress::Finished,
            run,
            overview: true,
            selected: None,
            board: Board::default(),
            outbox: HashMap::new(),
            checking: HashSet::new(),
            asked: HashMap::new(),
            beat: Instant::now(),
            saved: Instant::now(),
            cancelling: false,
            looking: false,
            pending: vec![],
        }
    }

    pub fn status(&self) -> Status {
        match self.run.progress {
            Progress::Paused => Status::NeedsReply,
            Progress::Running if self.run.needs().next().is_some() => Status::NeedsReply,
            Progress::Running => Status::Working,
            Progress::Cancelled => Status::Exited(0),
            Progress::Finished if self.seen => Status::Exited(0),
            Progress::Finished => Status::Done,
        }
    }
}

impl Workspace {
    pub fn load_flows(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.flows = self.store.flows()?;
        for (task, mut run) in self.store.runs()? {
            // Os agentes fecharam junto com o app; só a pessoa manda continuar.
            run.pause();
            self.runs.insert(task, LiveRun::new(run, window, cx));
        }
        self.lost_runs = self.store.unreadable_runs()?.into_iter().collect();
        Ok(())
    }

    /// Todas as pastas da tarefa: o tronco e os caminhos paralelos abertos.
    pub fn task_dirs(&self, id: i64) -> Vec<PathBuf> {
        match self.runs.get(&id) {
            Some(live) => live.run.places.values().map(|p| p.dir.clone()).collect(),
            None => self.any_task(id).map(|t| t.dir.clone()).into_iter().collect(),
        }
    }

    pub fn site(&self, project: i64) -> Option<Site> {
        let p = self.project(project)?;
        // Sem conseguir ler a aprovação, o preparo não roda.
        let approved = self.store.setup_approval(project).ok().flatten();
        let projects = self.projects.iter().map(|p| p.path.clone()).collect();
        Some(Site { repo: p.path.clone(), setup: p.setup.clone(), approved, projects })
    }

    /// “Ativo” só quando um processo da cópia foi visto escutando na porta.
    pub fn port_chip(&self, task: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, port, state) = self.port.filter(|(t, ..)| *t == task)?;
        let (key, label, color, note) = match state {
            Server::Free => (
                "porta-livre",
                format!("porta {port}"),
                muted(),
                "Porta sugerida a esta cópia, em PORTA. Ninguém escuta nela.",
            ),
            Server::Active => (
                "porta-ativa",
                format!("servidor ativo em {port}"),
                green(),
                "Um processo desta cópia está escutando na porta.",
            ),
            Server::Taken => (
                "porta-ocupada",
                format!("porta {port} ocupada · trocar"),
                coral(),
                "Outro programa usa a porta, e nada é encerrado. Clique para receber outra.",
            ),
        };
        let chip = path_chip("porta", IconName::Globe, label, color, note)
            .debug_selector(|| key.into())
            .when(state == Server::Taken, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.change_port(task, cx)))
            });
        Some(still().child(chip).into_any_element())
    }

    fn change_port(&mut self, task: i64, cx: &mut Context<Self>) {
        let Some(owner) = self.any_task(task) else { return };
        let (Some(site), dir) = (self.site(owner.project_id), owner.dir.clone()) else { return };
        match site.change_port(&dir) {
            Ok(port) => {
                self.port = None;
                let said = format!(
                    "Porta trocada para {port}. Abas já abertas continuam com a antiga em PORTA."
                );
                self.say(said, false, cx)
            }
            Err(e) => self.say(format!("Não consegui trocar a porta: {e:#}"), true, cx),
        }
        cx.notify();
    }

    fn site_of(&self, task: i64) -> Option<Site> {
        self.site(self.any_task(task)?.project_id)
    }

    /// Cria a cópia de trabalho e começa. O erro volta para a janela que pediu.
    #[allow(clippy::too_many_arguments)]
    pub fn create_flow_task(
        &mut self,
        project: i64,
        flow: i64,
        request: String,
        name: String,
        author: Option<(String, String)>,
        base: String,
        cancel: git::Cancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(flow) = self.flows.iter().find(|f| f.id == flow).map(|f| f.flow.clone()) else {
            return;
        };
        self.start_flow_task(project, flow, request, name, author, base, cancel, false, window, cx);
    }

    pub fn start_flow_task(
        &mut self,
        project: i64,
        flow: crate::flow::model::Flow,
        request: String,
        name: String,
        author: Option<(String, String)>,
        base: String,
        cancel: git::Cancel,
        background: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let return_to = self.active;
        let Some(site) = self.site(project) else { return };
        let title = task_title(&name, &request, &flow.name);
        let title2 = title.clone();
        let asked = cancel.clone();
        let work = cx.background_spawn(async move {
            // Uma recusa não pode deixar o autor gravado.
            asked.check()?;
            git::confirm_base(&site.repo, &base)?;
            if let Some((name, email)) = author {
                git::set_identity(&site.repo, &name, &email)?;
            }
            site.root(&title2, &base, &asked)
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = work.await;
            this.update_in(cx, |this, window, cx| {
                if cancel.is_set() {
                    if let (Ok(place), Some(site)) = (made, this.site(project)) {
                        cx.background_spawn(async move { site.undo([&place]) }).detach();
                    }
                    return;
                }
                let saved = made.and_then(|place| {
                    let mut task = Task {
                        id: 0,
                        project_id: project,
                        title,
                        harness: harness::FLOW.into(),
                        model: None,
                        dir: place.dir.clone(),
                        branch: Some(place.branch.clone()),
                        base_commit: Some(place.base.clone()),
                    };
                    if let Err(e) = this.store.add_task(&mut task) {
                        if let Some(site) = this.site(project) {
                            site.undo([&place]);
                        }
                        return Err(e);
                    }
                    Ok((task, place))
                });
                match saved {
                    Ok((task, place)) => {
                        let id = task.id;
                        this.tasks.push(task);
                        this.link_started(id, cx);
                        this.close_busy_modal();
                        this.begin_run(id, Run::new(flow, request, place), window, cx);
                        if background {
                            this.runs.get_mut(&id).unwrap().return_to = return_to;
                            this.focus_terminal(window, cx);
                        } else {
                            this.select_task(id, window, cx);
                        }
                    }
                    Err(e) => this.creation_failed("Não consegui começar", e, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Começa sem trocar o que está à frente.
    pub fn begin_run(
        &mut self,
        task: i64,
        mut run: Run,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let actions = run.start();
        self.runs.insert(task, LiveRun::new(run, window, cx));
        self.act(task, actions, window, cx);
        self.watch_runs(window, cx);
    }

    /// A tarefa do quadro que o fluxo fazia vai para revisão, com o que cada etapa disse.
    fn finish_card(&mut self, task: i64, cx: &mut Context<Self>) {
        let Some(owner) = self.any_task(task).cloned() else { return };
        let Some(live) = self.runs.get(&task) else { return };
        let Ok(board) = self.read_board(&owner) else { return };
        let (Some(card), Some(review)) = (board.working_on(task), board.column_for(Column::Review))
        else {
            return;
        };
        let mut note = format!("O fluxo {} terminou.", live.run.flow.name);
        if let Some(branch) = &owner.branch {
            note.push_str(&format!(" Branch: {branch}"));
        }
        for step in &live.run.flow.steps {
            // A anotação também é gravada: a saída dos testes não vai junto.
            let said = live.run.steps.get(&step.id).map(|s| without_output(&s.summary));
            let said = said.as_deref().map_or("", str::trim);
            if !said.is_empty() {
                let said: String = said.chars().take(MAX_SAID).collect();
                note.push_str(&format!("\n{}: {said}", step.name));
            }
        }
        let note: String = note.chars().take(kanban::MAX_NOTE).collect();
        let room = board.may_note(card).is_ok();
        let (id, project) = (card.id, owner.project_id);
        self.change_board(
            project,
            |s| {
                if room {
                    s.note_card(id, &owner.title, &note)?;
                }
                s.move_card(id, review, None, Some(task))
            },
            cx,
        );
    }

    /// Em que ponto o fluxo está, em uma linha.
    pub fn run_line(&self, task: i64) -> Option<String> {
        let live = self.runs.get(&task)?;
        let now: Vec<_> = live
            .run
            .flow
            .steps
            .iter()
            .filter(|s| !matches!(live.run.state(s.id), State::Idle | State::Done | State::Waiting))
            .map(|s| s.name.as_str())
            .collect();
        Some(match live.run.progress {
            Progress::Finished => "terminou".into(),
            Progress::Cancelled => "cancelado pela pessoa".into(),
            Progress::Paused => "pausado, a pessoa precisa continuar".into(),
            Progress::Running => now.join(", "),
        })
    }

    /// Confere a pasta, o git e os processos, e só então continua. Com `accept`, passa por
    /// cima do que a pessoa já viu na tela, menos do que não dá para ignorar.
    pub fn resume_run(
        &mut self,
        task: i64,
        accept: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.site_of(task).map(|s| s.repo) else { return };
        let open = self.open_steps(task, cx);
        let Some(live) = self.runs.get_mut(&task) else { return };
        if live.run.progress != Progress::Paused || std::mem::replace(&mut live.looking, true) {
            return;
        }
        let (run, token) = (live.run.clone(), live.token);
        let work = cx.background_spawn(async move { recovery::check(&run, &repo, &open) });
        cx.spawn_in(window, async move |this, cx| {
            let seen = work.await;
            this.update_in(cx, |this, window, cx| {
                this.checked(task, token, seen, accept, window, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn checked(
        &mut self,
        task: i64,
        token: u64,
        mut seen: Check,
        accept: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Some(live) = self.runs.get_mut(&task).filter(|l| l.token == token) else { return };
        live.looking = false;
        // Cancelado enquanto a conferência rodava.
        if live.run.progress != Progress::Paused {
            return;
        }
        // Um resultado recebido nesta sessão dispensa repetir o comando, mas não dispensa
        // conferir a pasta e o commit.
        seen.pending.retain(|p| {
            !(p.trouble == recovery::Trouble::Unknown
                && live
                    .deferred
                    .iter()
                    .any(|e| matches!(e, Event::Command {step,..} if *step == p.step)))
        });
        // Um problema novo precisa ser mostrado antes de ser aceito.
        let known = |p: &Pending| accept && p.trouble.may_skip() && live.pending.contains(p);
        if !seen.pending.iter().all(known) {
            live.selected = seen.pending.first().map(|p| p.step);
            live.pending = seen.pending;
            return;
        }
        live.pending.clear();
        // O tempo em pausa não entra no prazo.
        self.beat(task, window, cx);
        let Some(live) = self.runs.get_mut(&task) else { return };
        let mut keep = seen.keep;
        for event in &live.deferred {
            match event {
                Event::Command { step, .. }
                | Event::Notice { step, .. }
                | Event::Closed { step, .. }
                | Event::Failed { step, .. } => {
                    keep.insert(*step);
                }
                _ => {}
            }
        }
        let deferred = std::mem::take(&mut live.deferred);
        let mut actions = live.run.resume(&keep);
        for event in deferred {
            actions.extend(live.run.on(event));
        }
        self.act(task, actions, window, cx);
        self.watch_runs(window, cx);
    }

    /// As etapas cujo terminal ainda tem o programa rodando.
    fn open_steps(&self, task: i64, cx: &gpui::App) -> BTreeSet<StepId> {
        let tabs = self.terminals.get(&task).into_iter().flat_map(|s| &s.tabs);
        tabs.filter(|t| !matches!(t.view.read(cx).status(), Status::Exited(_)))
            .filter_map(|t| t.step)
            .collect()
    }

    /// Antes de sair: grava o prazo gasto e para os fluxos, para o fim dos terminais não
    /// parecer uma falha das etapas.
    pub fn settle_runs(&mut self) {
        for (task, live) in &mut self.runs {
            if live.run.progress != Progress::Running {
                continue;
            }
            let ran = live.beat.elapsed();
            live.beat += ran;
            live.run.on(Event::Clock { ran });
            live.run.pause();
            if let Err(e) = self.store.save_run(*task, &live.run) {
                eprintln!("enxame: não gravei o andamento do fluxo: {e:#}");
            }
        }
    }

    /// O primeiro clique pergunta; o segundo cancela. Nenhum processo é encerrado.
    fn cancel_run(&mut self, task: i64, cx: &mut Context<Self>) {
        let Some(live) = self.runs.get_mut(&task) else { return };
        cx.notify();
        if !std::mem::take(&mut live.cancelling) {
            live.cancelling = true;
            return;
        }
        if !live.run.cancel() {
            return;
        }
        // Um pedido que ainda não foi colado não sai mais.
        live.outbox.clear();
        live.deferred.clear();
        match self.store.save_run(task, &live.run) {
            Ok(()) => {
                self.say("Fluxo cancelado. O trabalho e os terminais continuam aqui.", false, cx)
            }
            Err(e) => self.say(
                format!("Cancelei, mas não gravei: ao reabrir, o fluxo volta pausado ({e:#})."),
                true,
                cx,
            ),
        }
    }

    // ---- motor ----

    /// Conta no prazo o tempo desde a última batida.
    fn beat(&mut self, task: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(live) = self.runs.get_mut(&task) else { return };
        let ran = live.beat.elapsed();
        live.beat += ran;
        let (spent, left) = (live.run.spent_ms, minutes_left(&live.run));
        let actions = live.run.on(Event::Clock { ran });
        if !actions.is_empty() {
            self.act(task, actions, window, cx);
            return;
        }
        if minutes_left(&live.run) != left {
            cx.notify();
        }
        // Gravar a cada ronda seria escrever no disco duas vezes por segundo.
        if live.run.spent_ms != spent && live.saved.elapsed() >= SAVE_CLOCK {
            live.saved = Instant::now();
            if let Err(e) = self.store.save_run(task, &live.run) {
                eprintln!("enxame: não gravei o prazo do fluxo: {e:#}");
            }
        }
    }

    fn tell(&mut self, task: i64, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        // O prazo pode ter acabado entre duas rondas: ele vale antes do que chegou agora.
        self.beat(task, window, cx);
        let Some(live) = self.runs.get_mut(&task) else { return };
        if live.run.progress == Progress::Paused && !matches!(event, Event::Clock { .. }) {
            live.deferred.push(event);
            return;
        }
        let before = live.run.clone();
        let actions = live.run.on(event);
        // A ronda repete perguntas; sem mudança não há o que gravar nem desenhar.
        if actions.is_empty() && live.run == before {
            return;
        }
        self.act(task, actions, window, cx);
    }

    fn act(
        &mut self,
        task: i64,
        actions: Vec<Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Grava antes de agir: se o app cair, o que começou aparece como interrompido.
        if let Some(live) = self.runs.get_mut(&task) {
            note_heads(&mut live.run, &actions);
            live.saved = Instant::now();
            if let Err(e) = self.store.save_run(task, &live.run) {
                live.run.pause();
                live.stopped = term::Event::new(Instant::now());
                self.say(
                    format!("Pausei o fluxo: não consegui gravar o andamento ({e:#})."),
                    true,
                    cx,
                );
                cx.notify();
                return;
            }
        }
        for action in actions {
            // Uma gravação que falhou no meio desta lista parou o fluxo.
            if self.runs.get(&task).is_some_and(|l| l.run.progress == Progress::Paused) {
                break;
            }
            match action {
                Action::Ask { step, round, fresh, follow, force, restart } => {
                    if let Err(e) =
                        self.ask_agent(task, step, round, fresh, follow, force, restart, window, cx)
                    {
                        let why = format!("O agente não abriu: {e:#}");
                        self.tell(task, Event::Failed { step, round, why }, window, cx);
                    }
                }
                Action::Command { step, round } => {
                    if let Err(e) = self.run_command(task, step, round, window, cx) {
                        let why = format!("O comando não abriu: {e:#}");
                        self.tell(task, Event::Failed { step, round, why }, window, cx);
                    }
                }
                Action::Split { from, lanes } => {
                    let from = self.runs.get(&task).and_then(|l| l.run.places.get(&from)).cloned();
                    let site = self.site_of(task);
                    let (Some(from), Some(site)) = (from, site) else { continue };
                    let steps: Vec<(StepId, u32)> = lanes
                        .iter()
                        .map(|(_, s)| (*s, self.runs.get(&task).map_or(0, |l| l.run.round(*s))))
                        .collect();
                    let undo = self.site_of(task);
                    let work = cx.background_spawn(async move { site.split(&from, &lanes) });
                    let token = self.runs.get(&task).map(|l| l.token);
                    cx.spawn_in(window, async move |this, cx| {
                        let made = work.await;
                        this.update_in(cx, |this, window, cx| {
                            let live = this.runs.get(&task).filter(|l| Some(l.token) == token);
                            let running = live.is_some_and(|l| l.run.progress == Progress::Running);
                            match made {
                                Ok(places) if running => {
                                    let steps = steps.into_iter().map(|(s, _)| s).collect();
                                    this.tell(task, Event::Lanes { steps, places }, window, cx)
                                }
                                // O fluxo parou ou saiu enquanto as cópias eram criadas.
                                Ok(places) => {
                                    if let Some(site) = undo {
                                        cx.background_spawn(
                                            async move { site.undo(places.values()) },
                                        )
                                        .detach();
                                    }
                                }
                                Err(e) if running => {
                                    let why = format!("Não consegui criar os caminhos: {e:#}");
                                    for (step, round) in steps {
                                        let why = why.clone();
                                        this.tell(
                                            task,
                                            Event::Failed { step, round, why },
                                            window,
                                            cx,
                                        );
                                    }
                                }
                                Err(_) => {}
                            }
                        })
                        .ok();
                    })
                    .detach();
                }
                Action::Merge { step, into, lanes, skip } => {
                    let Some(run) = self.runs.get(&task).map(|l| &l.run) else { continue };
                    let (places, round) = (&run.places, run.round(step));
                    let Some(into) = places.get(&into).cloned() else { continue };
                    let lanes: Vec<_> =
                        lanes.into_iter().map(|l| (l.clone(), places.get(&l).cloned())).collect();
                    let work = cx.background_spawn(async move {
                        work::merge(step, round, &into, &lanes, skip)
                    });
                    self.tell_later(task, window, cx, async move { vec![work.await] });
                }
                Action::Drop { lanes } => self.drop_lanes(task, lanes, window, cx),
                Action::Call { step, .. } => self.call_person(task, step, window, cx),
                Action::Finish => {
                    self.finish_card(task, cx);
                    // Quem confere o trabalho de um ajudante é quem o abriu.
                    let helped =
                        self.openers.get(&task).is_some_and(|o| self.terminals.contains_key(o));
                    let watching = helped
                        || self.active == Some(task)
                            && self.page == Page::Task
                            && window.is_window_active();
                    let event = term::Event::new(Instant::now());
                    if let Some(live) = self.runs.get_mut(&task) {
                        live.seen = watching;
                        live.stopped = event;
                    }
                    if helped {
                        self.wake_pilot(task, cx);
                    } else {
                        self.notify_person(task, None, event, Alert::FlowEnded, window, cx);
                    }
                }
            }
        }
        self.refresh_totals(task, cx);
        cx.notify();
    }

    fn tell_later(
        &mut self,
        task: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
        events: impl std::future::Future<Output = Vec<Event>> + 'static,
    ) {
        let token = self.runs.get(&task).map(|l| l.token);
        cx.spawn_in(window, async move |this, cx| {
            let events = events.await;
            this.update_in(cx, |this, window, cx| {
                if this.runs.get(&task).map(|l| l.token) != token {
                    return;
                }
                for event in events {
                    if let Event::Notice { step, round, .. } | Event::Failed { step, round, .. } =
                        &event
                    {
                        if let Some(live) = this.runs.get_mut(&task) {
                            live.checking.remove(&(*step, *round));
                        }
                    }
                    this.tell(task, event, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Uma etapa precisa da pessoa.
    fn call_person(
        &mut self,
        task: i64,
        step: StepId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = self.step_tab(task, step).map(|(_, t)| t.view.clone());
        let Some(live) = self.runs.get_mut(&task) else { return };
        let State::Needs(need) = live.run.state(step) else { return };
        let alert = match need.reason {
            _ if need.question => Alert::StepQuestion,
            Reason::Decision => Alert::StepDecision,
            Reason::Failure => Alert::StepFailure,
        };
        // A pergunta que some e volta à tela chama de novo, mas é o mesmo evento.
        let asked = view.as_ref().filter(|_| need.question).and_then(|v| v.read(cx).question());
        let event = asked.unwrap_or_else(|| term::Event::new(Instant::now()));
        live.calls.insert(step, event);
        // Quem já está respondendo a uma etapa continua nela.
        let answering = live.selected.is_some_and(|s| matches!(live.run.state(s), State::Needs(_)));
        if !answering {
            live.selected = Some(step);
        }
        let tab = view.map(|v| v.entity_id().as_u64());
        self.notify_person(task, tab, event, alert, window, cx);
    }

    fn step_tab(&self, task: i64, step: StepId) -> Option<(usize, &Tab)> {
        let set = self.terminals.get(&task)?;
        let flow = &self.runs.get(&task)?.run.flow;
        let root = flow.conversation_root(step);
        set.tabs
            .iter()
            .enumerate()
            .find(|(_, t)| t.step.is_some_and(|s| flow.conversation_root(s) == root))
    }

    #[allow(clippy::too_many_arguments)]
    fn ask_agent(
        &mut self,
        task: i64,
        step: StepId,
        round: u32,
        fresh: String,
        follow: String,
        force: bool,
        restart: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let Some(live) = self.runs.get(&task) else { return Ok(()) };
        let (Some(def), Some(place)) = (live.run.flow.step(step), live.run.place(step)) else {
            anyhow::bail!("a pasta desta etapa não existe mais");
        };
        // A declaração pode ter mudado com o fluxo pausado ou andando.
        if let Some(why) = live.run.flow.rival_loop(|id| self.harness(id)) {
            anyhow::bail!(why);
        }
        let (def, dir) = (def.clone(), place.dir.clone());
        if !dir.is_dir() {
            anyhow::bail!("a pasta {} não existe mais", dir.display());
        }
        notice::prepare(&dir, step, round)?;
        // A aba pertence à conversa; o dono atual recebe eventos, perguntas e saídas.
        // Uma mudança de etapa precisa das instruções completas, não só do resumo.
        let existing = self.step_tab(task, step).map(|(index, tab)| (index, tab.step));
        let changed = existing.is_some_and(|(_, owner)| owner != Some(step));
        if let Some((index, _)) = existing {
            if let Some(set) = self.terminals.get_mut(&task) {
                set.tabs[index].step = Some(step);
                set.tabs[index].label = def.name.clone().into();
            }
        }
        let open = self.step_tab(task, step).is_some_and(|(_, tab)| {
            let view = tab.view.read(cx);
            // Trocar o terminal apagaria o que a pessoa escreveu ou a pergunta que ela vê:
            // nesse caso o pedido espera na fila, como sempre.
            let busy = view.has_draft() || view.asking();
            !matches!(view.status(), Status::Exited(_)) && (!restart || busy)
        });
        let now = Instant::now();
        if let Some(live) = self.runs.get_mut(&task) {
            live.asked.insert(step, now);
            live.outbox.remove(&step);
            if open {
                live.outbox.insert(
                    step,
                    Letter { text: if changed { fresh } else { follow }, force, since: now },
                );
                return Ok(());
            }
        }
        let h = self.harness(&def.harness).allowing(&notice::command_path(&dir, step));
        if def.conversation_from.is_some() {
            self.say(
                format!(
                    "“{}” começou uma conversa nova: o terminal anterior não está aberto. \
                 A tarefa e o resumo foram incluídos.",
                    def.name
                ),
                false,
                cx,
            );
        }
        let model = Some(def.model.trim()).filter(|m| !m.is_empty());
        let launch = Launch {
            program: harness::expand_home(&h.command).to_string_lossy().into_owned(),
            args: h.arguments(Start::New { prompt: &fresh, model }),
            cwd: dir,
            path_env: Some(harness::login_path().into()),
            env: vec![],
            unset_env: h.unset_env(),
        };
        self.open_terminal(task, launch, Role::Step(step, def.name), window, cx)?;
        self.confirm_sent(task, step, round, window, cx);
        Ok(())
    }

    /// Grava que o pedido chegou, e a que processo.
    fn confirm_sent(
        &mut self,
        task: i64,
        step: StepId,
        round: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let process = self.step_tab(task, step).and_then(|(_, t)| t.view.read(cx).process());
        self.tell(task, Event::Sent { step, round, process }, window, cx);
    }

    fn run_command(
        &mut self,
        task: i64,
        step: StepId,
        round: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        // Um teste que passou do prazo continua rodando: o resultado dele é o que falta.
        if self.open_steps(task, cx).contains(&step) {
            self.confirm_sent(task, step, round, window, cx);
            return Ok(());
        }
        let Some(live) = self.runs.get(&task) else { return Ok(()) };
        let (Some(def), Some(place)) = (live.run.flow.step(step), live.run.place(step)) else {
            anyhow::bail!("a pasta desta etapa não existe mais");
        };
        let launch = Launch {
            program: harness::shell(),
            args: vec!["-c".into(), def.text.clone()],
            cwd: place.dir.clone(),
            path_env: Some(harness::login_path().into()),
            env: vec![],
            unset_env: vec![],
        };
        let name = def.name.clone();
        self.open_terminal(task, launch, Role::Step(step, name), window, cx)?;
        self.confirm_sent(task, step, round, window, cx);
        Ok(())
    }

    fn drop_lanes(
        &mut self,
        task: i64,
        lanes: Vec<(String, crate::flow::engine::Place)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.runs.get(&task) else { return };
        let all = live.run.flow.analyze().lanes;
        let gone: Vec<StepId> = all
            .iter()
            .filter(|(_, lane)| lanes.iter().any(|(l, _)| lane.starts_with(l.as_str())))
            .map(|(id, _)| *id)
            .collect();
        for step in gone {
            if let Some((index, _)) = self.step_tab(task, step) {
                self.remove_tab(task, index, window, cx);
            }
        }
        let Some(site) = self.task(task).and_then(|t| self.site(t.project_id)) else { return };
        let places: Vec<_> = lanes.into_iter().map(|(_, p)| p).collect();
        let work = cx.background_spawn(async move { site.discard(&places) });
        cx.spawn(async move |this, cx| {
            let kept = work.await;
            if let Some(dir) = kept.first() {
                let text =
                    format!("Há arquivos sem commit em {}, então a pasta ficou.", dir.display());
                this.update(cx, |this, cx| this.say(text, false, cx)).ok();
            }
        })
        .detach();
    }

    /// O terminal de uma etapa mudou de estado. Só o encerramento importa aqui; o resto
    /// é visto na ronda.
    pub fn on_step_status(
        &mut self,
        task: i64,
        step: StepId,
        view: gpui::EntityId,
        status: Status,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Status::Exited(code) = status else { return };
        // O terminal pode já ter sido trocado por outro da mesma etapa.
        let Some((_, tab)) = self
            .step_tab(task, step)
            .filter(|(_, t)| t.step == Some(step) && t.view.entity_id() == view)
        else {
            return;
        };
        let output = work::tail(&tab.view.read(cx).text(300), 60);
        let Some(live) = self.runs.get(&task) else { return };
        let round = live.run.round(step);
        let event = if live.run.flow.step(step).is_some_and(|s| s.kind == Kind::Command) {
            Event::Command { step, round, code, output }
        } else if live.checking.contains(&(step, round)) || self.notice(task, step, round).is_some()
        {
            // Avisou e saiu: a ronda cuida do aviso.
            return;
        } else {
            Event::Closed { step, round }
        };
        self.tell(task, event, window, cx);
    }

    fn notice(&self, task: i64, step: StepId, round: u32) -> Option<notice::Notice> {
        let place = self.runs.get(&task)?.run.place(step)?;
        notice::read(&place.dir, step, round)
    }

    /// Enquanto houver fluxo andando, passa de tempo em tempo olhando avisos e silêncios.
    fn watch_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.runs_job.is_some() {
            return;
        }
        self.runs_job = Some(cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            let more = this.update_in(cx, |this, window, cx| {
                let running: Vec<i64> = this
                    .runs
                    .iter()
                    .filter(|(_, l)| l.run.progress == Progress::Running)
                    .map(|(id, _)| *id)
                    .collect();
                for task in &running {
                    this.round_of(*task, window, cx);
                }
                if running.is_empty() {
                    this.runs_job = None;
                }
                !running.is_empty()
            });
            if !matches!(more, Ok(true)) {
                break;
            }
        }));
    }

    fn round_of(&mut self, task: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.beat(task, window, cx);
        let Some(live) = self.runs.get(&task) else { return };
        let steps: Vec<(StepId, u32, Kind)> = live
            .run
            .steps
            .iter()
            .filter(|(_, s)| matches!(s.state, State::Working | State::Needs(_)))
            .filter_map(|(id, s)| Some((*id, s.round, live.run.flow.step(*id)?.kind, s.resolving)))
            .filter(|(_, _, kind, resolving)| {
                matches!(kind, Kind::Agent | Kind::Command) || (*kind == Kind::Join && *resolving)
            })
            .map(|(id, round, kind, _)| (id, round, kind))
            .collect();
        for (step, round, kind) in steps {
            if kind == Kind::Command {
                if self.step_tab(task, step).is_none() {
                    self.tell(task, Event::Closed { step, round }, window, cx);
                }
            } else if let Some(found) = self.notice(task, step, round) {
                self.check_notice(task, step, round, found, window, cx);
            } else {
                self.look_at(task, step, round, window, cx);
            }
        }
    }

    fn check_notice(
        &mut self,
        task: i64,
        step: StepId,
        round: u32,
        found: notice::Notice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.runs.get_mut(&task) else { return };
        if !live.checking.insert((step, round)) {
            return;
        }
        let run = live.run.clone();
        let work = cx.background_spawn(async move { work::problem(&run, step) });
        self.tell_later(task, window, cx, async move {
            match work.await {
                Ok(problem) => vec![Event::Notice { step, round, notice: found, problem }],
                Err(e) => {
                    let why = format!("Não consegui conferir o worktree: {e:#}");
                    vec![Event::Failed { step, round, why }]
                }
            }
        });
    }

    /// Sem aviso ainda: entrega pedidos, percebe perguntas e silêncio.
    fn look_at(
        &mut self,
        task: i64,
        step: StepId,
        round: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = self.step_tab(task, step).map(|(_, t)| t.view.clone());
        let Some(live) = self.runs.get_mut(&task) else { return };
        let Some(view) = view else {
            self.tell(task, Event::Closed { step, round }, window, cx);
            return;
        };
        let (status, quiet, asking) = {
            let v = view.read(cx);
            (v.status(), v.quiet_for(), v.asking())
        };
        let working = *live.run.state(step) == State::Working;
        // Um menu que acabou de aparecer pode estar só passando; um já anunciado
        // vale até sumir da tela.
        if status == Status::NeedsReply || (asking && (!working || quiet >= SETTLE)) {
            if working {
                self.tell(task, Event::Asking { step, round }, window, cx);
            }
            return;
        }
        if !working {
            live.asked.insert(step, Instant::now());
            self.tell(task, Event::Answered { step, round }, window, cx);
            return;
        }
        if let Some(letter) = live.outbox.get(&step) {
            if quiet < SETTLE && letter.since.elapsed() < PATIENCE {
                return;
            }
            let (text, force) = (letter.text.clone(), letter.force);
            let result = view.update(cx, |v, cx| v.deliver(&text, force, cx));
            if result != Delivery::Asking {
                live.outbox.remove(&step);
                live.asked.insert(step, Instant::now());
            }
            match result {
                Delivery::Sent => self.confirm_sent(task, step, round, window, cx),
                Delivery::Asking => self.tell(task, Event::Asking { step, round }, window, cx),
                // O encerramento do terminal chega por conta própria.
                Delivery::Closed | Delivery::Unseen => {}
                Delivery::Draft => self.tell(task, Event::Draft { step, round }, window, cx),
            }
            return;
        }
        let since = live.asked.get(&step).map_or(Duration::MAX, |t| t.elapsed());
        if status != Status::Working && quiet >= SILENCE && since >= SILENCE {
            live.asked.insert(step, Instant::now());
            self.tell(task, Event::Silent { step, round }, window, cx);
        }
    }

    /// O que espera a pessoa num fluxo: perguntas nas abas das etapas, chamados no quadro.
    pub fn run_waits(&self, task: i64, cx: &gpui::App) -> Vec<Item> {
        let Some(live) = self.runs.get(&task) else { return vec![] };
        let stopped =
            Item { place: Place::Flow { task }, kind: waiting::Kind::Ready, event: live.stopped };
        match live.run.progress {
            Progress::Paused => return vec![stopped],
            Progress::Cancelled => return vec![],
            Progress::Finished if live.seen => return vec![],
            Progress::Finished => return vec![stopped],
            Progress::Running => {}
        }
        let wait = |step: StepId| {
            let need = match live.run.state(step) {
                State::Working => None,
                State::Needs(need) => Some(need),
                _ => return None,
            };
            let tab = self.step_tab(task, step).map(|(_, tab)| &tab.view);
            // A pergunta na tela vale antes mesmo de a ronda passar por ela.
            let asking = tab.filter(|v| {
                v.read(cx).status() == Status::NeedsReply || need.is_some_and(|n| n.question)
            });
            let called = need.and_then(|_| live.calls.get(&step).copied());
            if let Some(view) = asking {
                return Some(Item {
                    place: Place::Tab { task, tab: view.entity_id().as_u64() },
                    kind: waiting::Kind::Question,
                    event: view.read(cx).question().or(called)?,
                });
            }
            let kind = match need?.reason {
                Reason::Decision => waiting::Kind::Question,
                Reason::Failure => waiting::Kind::Failure,
            };
            Some(Item { place: Place::Step { task, step }, kind, event: called? })
        };
        live.run.flow.steps.iter().filter_map(|s| wait(s.id)).collect()
    }

    // ---- tela ----

    fn show_step(&mut self, task: i64, step: StepId, window: &mut Window, cx: &mut Context<Self>) {
        match self.step_tab(task, step).map(|(i, _)| i) {
            Some(index) => self.select_tab(index, window, cx),
            None => self.say("O terminal desta etapa não está aberto.", false, cx),
        }
    }

    pub fn show_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panels.request = true;
        if let Some(live) = self.active.and_then(|id| self.runs.get_mut(&id)) {
            live.overview = true;
        }
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn choose(
        &mut self,
        task: i64,
        step: StepId,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if choice == Choice::Open {
            self.show_step(task, step, window, cx);
            return;
        }
        let Some(live) = self.runs.get(&task) else { return };
        let Some(reply) = live.replies.get(&step).cloned() else { return };
        let text = reply.read(cx).value().to_string();
        if choice == Choice::Hypothesis && text.trim().is_empty() {
            self.say("Escreva a hipótese antes: sem ela o agente repetiria o mesmo.", false, cx);
            return;
        }
        // Rodar o teste de novo não usa o texto: a hipótese em rascunho fica.
        let command = live.run.flow.step(step).is_some_and(|s| s.kind == Kind::Command);
        if command && choice != Choice::Hypothesis {
            self.tell(task, Event::Choose { step, choice, text: String::new() }, window, cx);
            return;
        }
        reply.update(cx, |r, cx| r.set_value("", window, cx));
        self.tell(task, Event::Choose { step, choice, text }, window, cx);
    }

    /// As abas de um fluxo rodando: o quadro e o terminal de cada etapa.
    pub fn quick_ralph_tabs(&self, project: i64, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut ids: Vec<_> = self
            .tasks
            .iter()
            .filter(|t| {
                t.project_id == project
                    && self.runs.get(&t.id).is_some_and(|l| l.run.flow.name == "Ralph")
            })
            .map(|t| t.id)
            .collect();
        ids.sort();
        ids.into_iter()
            .map(|id| {
                let run = &self.runs[&id].run;
                let label = format!(
                    "Ralph · {} · {}",
                    run.summary_state(),
                    ralph_line(run).unwrap_or_default()
                );
                tab_box(("ralph", id as u64), false)
                    .child(label)
                    .debug_selector(|| "aba-ralph".into())
                    .on_click(cx.listener(move |this, _, w, cx| this.select_task(id, w, cx)))
                    .into_any_element()
            })
            .collect()
    }

    fn pause_run(&mut self, task: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.beat(task, window, cx);
        let Some(live) = self.runs.get_mut(&task) else { return };
        live.run.pause();
        if let Err(e) = self.store.save_run(task, &live.run) {
            self.say(format!("Pausei, mas não gravei: {e:#}"), true, cx);
        }
        cx.notify();
    }

    pub fn render_flow_tabs(&self, task: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let live = self.runs.get(&task)?;
        let set = self.terminals.get(&task);
        let overview = live.overview;
        let tabs: Vec<_> = set
            .into_iter()
            .flat_map(|s| s.tabs.iter().enumerate())
            .map(|(i, tab)| {
                let on = !overview && set.is_some_and(|s| s.active == i);
                let mark = tab
                    .step
                    .and_then(|s| state_look(live, s))
                    .map(|(color, filled, said)| tab_mark(color, filled, said))
                    .or_else(|| self.render_command_mark(&tab.view, cx));
                tab_box(("aba", i), on)
                    .pr(px(4.))
                    .children(mark)
                    .child(tab.label.clone())
                    .child(
                        icon_button(
                            ("fechar-aba", i),
                            IconName::Close,
                            "Fechar (Ctrl Shift W)",
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(i, window, cx)
                            }),
                        )
                        .size(px(22.)),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.select_tab(i, window, cx)),
                    )
            })
            .collect();
        Some(
            still()
                .id("abas-do-fluxo")
                .min_w_0()
                .overflow_x_scroll()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    tab_box("aba-fluxo", overview)
                        .child(if live.run.flow.name == "Ralph" { "Ralph" } else { "Fluxo" })
                        .on_click(
                            cx.listener(|this, _, window, cx| this.show_overview(window, cx)),
                        ),
                )
                .children(tabs)
                .child(icon_button(
                    "novo-terminal",
                    IconName::Plus,
                    "Nova aba (Ctrl Shift T)",
                    cx.listener(|this, _, window, cx| this.open_shell(window, cx)),
                ))
                .into_any_element(),
        )
    }

    pub fn render_flow_task(&mut self, task: i64, cx: &mut Context<Self>) -> AnyElement {
        if let Some(live) = self.runs.get_mut(&task) {
            live.board.settle(&live.run.flow);
        }
        let Some(live) = self.runs.get(&task) else { return div().into_any_element() };
        match self.active_tab() {
            Some(tab) => {
                let view = tab.view.clone();
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.render_ralph_controls(task, live, cx))
                    .child(div().flex_1().min_h_0().child(view))
                    .children(self.render_command_bar(tab, cx))
                    .into_any_element()
            }
            None => self.render_overview(task, live, cx),
        }
    }

    /// No lugar do quadro, quando o andamento gravado não dá para ler.
    pub fn render_lost_run(&self, task: i64) -> Option<AnyElement> {
        let why = self.lost_runs.get(&task)?;
        let dir = self.any_task(task).map(|t| t.dir.display().to_string()).unwrap_or_default();
        let text = format!(
            "Não consegui ler o andamento deste fluxo: {why}. Ele continua no banco, sem \
             mudança, e nada foi iniciado. O trabalho está em {dir}."
        );
        Some(
            div()
                .size_full()
                .p(px(24.))
                .debug_selector(|| "andamento-ilegivel".into())
                .child(paragraph("Andamento ilegível", text))
                .into_any_element(),
        )
    }

    /// O quadro num painel que não passa por `active_tab`.
    pub fn render_flow_overview(&mut self, task: i64, cx: &mut Context<Self>) -> AnyElement {
        if let Some(live) = self.runs.get_mut(&task) {
            live.board.settle(&live.run.flow);
        }
        let Some(live) = self.runs.get(&task) else { return div().into_any_element() };
        self.render_overview(task, live, cx)
    }

    fn render_overview(&self, task: i64, live: &LiveRun, cx: &mut Context<Self>) -> AnyElement {
        let lanes = live.run.flow.analyze().lanes;
        let picture = board::draw(&live.board, &live.run.flow, Extra::default(), |s| Look {
            harness: Some(self.harness(&s.harness)),
            selected: live.selected == Some(s.id),
            state: state_look(live, s.id),
            lane: lanes.get(&s.id).cloned().unwrap_or_default(),
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_ralph_controls(task, live, cx))
            .when(live.run.progress == Progress::Paused, |d| {
                d.child(self.render_paused(task, live, cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.board_events("quadro-rodando", picture, cx))
                            .child(zoom_controls(live.board.zoom, cx)),
                    )
                    .child(self.render_run_panel(task, live, cx)),
            )
            .into_any_element()
    }

    fn render_ralph_controls(
        &self,
        task: i64,
        live: &LiveRun,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if live.run.flow.name != "Ralph" {
            return div();
        }
        let status = format!(
            "{} · {}{}",
            live.run.summary_state(),
            ralph_line(&live.run).unwrap_or_default(),
            live.run.cause().map(|c| format!(" · {}", c.label())).unwrap_or_default()
        );
        let back = live.return_to.filter(|id| self.task(*id).is_some());
        div()
            .flex_none()
            .p(px(8.))
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(div().debug_selector(|| "estado-ralph".into()).child(status))
            .when(live.run.progress == Progress::Running, |d| {
                d.child(
                    secondary(
                        "pausar-ralph",
                        "Pausar",
                        cx.listener(move |this, _, w, cx| this.pause_run(task, w, cx)),
                    )
                    .debug_selector(|| "pausar-ralph".into()),
                )
            })
            .child(
                secondary(
                    "registro-ralph",
                    "Abrir registro",
                    cx.listener(move |this, _, w, cx| {
                        if let Some(live) = this.runs.get(&task) {
                            let record = live.run.record();
                            this.open_modal(super::modals::Modal::Record(record), w, cx);
                        }
                    }),
                )
                .debug_selector(|| "registro-ralph".into()),
            )
            .children((!live.overview).then(|| self.render_cancel(task, live, cx)).flatten())
            .children(
                (matches!(live.run.progress, Progress::Paused | Progress::Cancelled)
                    && (!self.open_steps(task, cx).is_empty()
                        || live.run.steps.values().any(|s| {
                            s.dispatch
                                .as_ref()
                                .and_then(|d| d.process.as_ref())
                                .is_some_and(|p| p.alive())
                        })))
                .then_some("Há programas ainda rodando; eles não foram encerrados."),
            )
            .when_some(back, |d, id| {
                d.child(
                    secondary(
                        "voltar-shell",
                        "Voltar ao shell",
                        cx.listener(move |this, _, w, cx| this.select_task(id, w, cx)),
                    )
                    .debug_selector(|| "voltar-shell".into()),
                )
            })
    }

    /// A faixa do fluxo parado: o que impede de continuar, a última falha e o saldo.
    fn render_paused(&self, task: i64, live: &LiveRun, cx: &mut Context<Self>) -> gpui::Div {
        let retry = cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
            this.resume_run(task, false, window, cx)
        });
        let accept = cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
            this.resume_run(task, true, window, cx)
        });
        let area = div()
            .flex_none()
            .px(px(16.))
            .py(px(10.))
            .border_b_1()
            .border_color(line())
            .bg(coral().opacity(0.1))
            .text_size(px(13.))
            .line_height(px(20.));
        if live.pending.is_empty() {
            let text = if live.looking {
                "Conferindo a pasta, o git e os processos…"
            } else {
                "O fluxo está pausado: novos disparos estão suspensos. Programas já abertos podem continuar rodando. Ao retomar, confiro a pasta e o git e mantenho a tentativa."
            };
            return area
                .flex()
                .items_center()
                .gap(px(12.))
                .child(div().flex_1().min_w_0().child(text))
                .child(
                    primary("retomar-fluxo", "Retomar", retry)
                        .debug_selector(|| "retomar-fluxo".into()),
                );
        }
        let list = live.pending.iter().map(|p| {
            let name = live.run.flow.step(p.step).map_or("", |s| s.name.as_str());
            div()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("{name}: {}", p.trouble.label())),
                )
                .child(p.why.clone())
        });
        let again = if live.looking { "Conferindo…" } else { "Conferir de novo" };
        let skip = live.pending.iter().all(|p| p.trouble.may_skip());
        area.flex()
            .flex_col()
            .gap(px(10.))
            .child("Não retomei o fluxo. Nada foi iniciado nem apagado.")
            .children(list)
            .children(live.run.last_failure().map(|f| format!("Última falha: {f}")))
            .children(ralph_line(&live.run))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        primary("conferir-fluxo", again, retry)
                            .debug_selector(|| "conferir-fluxo".into()),
                    )
                    .when(skip, |d| {
                        d.child(
                            secondary("continuar-fluxo", "Continuar assim mesmo", accept)
                                .debug_selector(|| "continuar-fluxo".into()),
                        )
                    })
                    // A confirmação aparece no painel ao lado.
                    .when(!live.cancelling, |d| {
                        d.child(secondary(
                            "desistir-fluxo",
                            "Cancelar fluxo",
                            cx.listener(move |this, _, _, cx| this.cancel_run(task, cx)),
                        ))
                    }),
            )
    }

    fn render_run_panel(&self, task: i64, live: &LiveRun, cx: &mut Context<Self>) -> AnyElement {
        let running = live.run.progress == Progress::Running;
        let needs: Vec<StepId> = live.run.needs().map(|(id, _)| id).collect();
        let step =
            live.selected.filter(|s| live.run.flow.step(*s).is_some()).or(needs.first().copied());
        let others = needs
            .iter()
            .filter(|id| Some(**id) != step)
            .map(|id| {
                let id = *id;
                let name = live.run.flow.step(id).map(|s| s.name.clone()).unwrap_or_default();
                div()
                    .id(("outra", id as u64))
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(coral().opacity(0.5))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .hover(|s| s.bg(hover()))
                    .child(dot(DOT, coral(), true))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(live) = this.runs.get_mut(&task) {
                            live.selected = Some(id);
                        }
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();
        let mut panel = div()
            .id("painel-do-fluxo")
            .w(px(300.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(line())
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .children(
                ralph_line(&live.run)
                    .map(|line| div().text_size(px(12.5)).text_color(muted()).child(line)),
            );
        if !others.is_empty() {
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(field_label("Também precisam de você"))
                    .children(others),
            );
        }
        let Some(def) = step.and_then(|s| live.run.flow.step(s)) else {
            let text = match live.run.progress {
                Progress::Finished => "O fluxo terminou. Clique numa etapa para ver o resumo dela.",
                Progress::Cancelled => {
                    "O fluxo foi cancelado e nada mais começa. O trabalho continua na pasta e na \
                     branch."
                }
                _ => "Clique numa etapa para ver o que ela recebeu e o que respondeu.",
            };
            return panel
                .child(paragraph("Tarefa", live.run.request.clone()))
                .child(div().text_size(px(12.5)).text_color(faint()).child(text))
                .children(self.render_cancel(task, live, cx))
                .into_any_element();
        };
        let id = def.id;
        let state = live.run.steps.get(&id).cloned().unwrap_or_default();
        let (color, _, label) =
            state_look(live, id).unwrap_or((muted(), false, "ainda não começou".into()));
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(board::step_tile(def.kind, Some(&self.harness(&def.harness)), 28.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(def.name.clone()),
                        )
                        .child(div().text_size(px(12.)).text_color(color).child(label)),
                ),
        );
        if let State::Needs(need) = &state.state {
            // Só pede texto quando alguma das escolhas usa o texto.
            let writes = need.choices.iter().any(|c| {
                matches!(c, Choice::Adjust | Choice::Retry | Choice::Again | Choice::Extend)
            }) && def.kind != Kind::Command
                || need.choices.contains(&Choice::Hypothesis);
            let buttons = need.choices.iter().enumerate().map(|(i, choice)| {
                let choice = *choice;
                let go = cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window, cx| {
                    this.choose(task, id, choice, window, cx)
                });
                if i == 0 {
                    primary(("escolha", i), choice.label(), go)
                } else {
                    secondary(("escolha", i), choice.label(), go)
                }
            });
            panel = panel.child(
                div()
                    .p(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(coral().opacity(0.6))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .children(need.cause.map(|c| {
                        div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(c.label())
                    }))
                    .child(div().text_size(px(13.)).line_height(px(20.)).child(need.why.clone()))
                    .when(running, |d| {
                        d.children(
                            live.replies
                                .get(&id)
                                .filter(|_| writes)
                                .map(|r| Textarea::new(r).h(px(76.))),
                        )
                        .child(div().flex().flex_wrap().gap(px(8.)).children(buttons))
                    }),
            );
        }
        if !def.text.trim().is_empty() {
            panel = panel.child(paragraph("O que ela faz", def.text.clone()));
        }
        if !state.received.is_empty() {
            panel = panel.child(paragraph("O que recebeu", state.received.clone()));
        }
        // Num pedido de ajuda o cartão de cima já traz a resposta.
        if !state.summary.is_empty() && !matches!(state.state, State::Needs(_)) {
            panel = panel.child(paragraph("O que respondeu", state.summary.clone()));
        }
        if self.step_tab(task, id).is_some() && !matches!(state.state, State::Needs(_)) {
            panel = panel.child(div().flex().child(secondary(
                "ver-terminal",
                "Abrir terminal",
                cx.listener(move |this, _, window, cx| this.show_step(task, id, window, cx)),
            )));
        }
        panel.children(self.render_cancel(task, live, cx)).into_any_element()
    }

    fn render_cancel(
        &self,
        task: i64,
        live: &LiveRun,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !matches!(live.run.progress, Progress::Running | Progress::Paused) {
            return None;
        }
        let cancel = cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
            this.cancel_run(task, cx);
        });
        let area = div().pt(px(14.)).border_t_1().border_color(line()).flex().flex_col();
        if !live.cancelling {
            let button = secondary("cancelar-fluxo", "Cancelar fluxo", cancel);
            return Some(area.child(div().flex().child(button)).into_any_element());
        }
        Some(
            area.gap(px(10.))
                .child(div().text_size(px(13.)).line_height(px(20.)).child(
                    "Nenhuma etapa nova vai começar, e não dá para retomar. O que está aberto \
                     continua aberto, e os arquivos e commits ficam.",
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(secondary(
                            "nao-cancelar",
                            "Voltar",
                            cx.listener(move |this, _, _, cx| {
                                if let Some(live) = this.runs.get_mut(&task) {
                                    live.cancelling = false;
                                }
                                cx.notify();
                            }),
                        ))
                        .child(primary("confirmar-cancelar", "Cancelar de vez", cancel)),
                )
                .into_any_element(),
        )
    }
}

/// Anota em que commit está a pasta de cada etapa que vai começar. É uma leitura curta do
/// git, feita aqui para ser gravada antes do envio.
fn note_heads(run: &mut Run, actions: &[Action]) {
    for action in actions {
        let steps = match action {
            Action::Ask { step, .. } | Action::Command { step, .. } => vec![*step],
            Action::Merge { step, .. } => vec![*step],
            Action::Split { lanes, .. } => lanes.iter().map(|(_, step)| *step).collect(),
            Action::Drop { .. } | Action::Call { .. } | Action::Finish => vec![],
        };
        let Some(place) = steps.first().and_then(|s| run.ground(*s)) else { continue };
        let head = git::head_commit(&place.dir).ok();
        for step in steps {
            run.note_head(step, head.clone());
        }
    }
}

/// Minutos que restam do prazo, arredondados para cima: "0 min" só quando acabou.
fn minutes_left(run: &Run) -> Option<u64> {
    run.remaining().map(|left| left.as_millis().div_ceil(60_000) as u64)
}

/// Em que tentativa um Ralph está e quanto resta do prazo.
fn ralph_line(run: &Run) -> Option<String> {
    let (now, total) = run.attempt()?;
    let open = matches!(run.progress, Progress::Running | Progress::Paused);
    let left = minutes_left(run).filter(|_| open).map(|m| format!(" · restam {m} min de trabalho"));
    Some(format!("Tentativa {now} de {total}{}", left.unwrap_or_default()))
}

fn paragraph(label: &'static str, text: String) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(field_label(label))
        .child(div().text_size(px(13.)).line_height(px(20.)).child(text))
}

fn tab_box(id: impl Into<gpui::ElementId>, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex_none()
        .h(px(30.))
        .px(px(12.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .gap(px(7.))
        .text_size(px(13.))
        .text_color(if on { text() } else { muted() })
        .when(on, |d| d.bg(selected()))
        .cursor_pointer()
        .hover(|s| s.text_color(text()))
}

/// Cor, ponto cheio ou vazio, e o texto do estado. `None`: ainda não começou.
fn state_look(live: &LiveRun, step: StepId) -> Option<(Hsla, bool, SharedString)> {
    let s = live.run.steps.get(&step)?;
    let paused = live.run.progress == Progress::Paused;
    Some(match &s.state {
        State::Idle => return None,
        State::Done => match s.ended {
            Some(why) => (if why.good() { green() } else { muted() }, true, why.label().into()),
            None => (green(), true, "terminou".into()),
        },
        _ if live.run.progress == Progress::Cancelled => (muted(), true, "cancelada".into()),
        State::Needs(_) => (coral(), true, "precisa de você".into()),
        _ if paused => (muted(), true, "novos disparos pausados".into()),
        State::Preparing => (text(), true, "criando a cópia".into()),
        State::Waiting => {
            let text = match s.arrived.len() {
                1 => "1 caminho chegou".to_string(),
                n => format!("{n} caminhos chegaram"),
            };
            (muted(), true, text.into())
        }
        State::Working if s.resolving => (text(), true, "resolvendo conflito".into()),
        State::Working if live.run.flow.attempts.is_some() => {
            let (now, total) = live.run.attempt().unwrap_or((1, 1));
            (text(), true, format!("tentativa {now} de {total}").into())
        }
        State::Working if s.round > 1 => {
            (text(), true, format!("trabalhando, {}ª vez", s.round).into())
        }
        State::Working => (text(), true, "trabalhando".into()),
    })
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod conversation_tests;
