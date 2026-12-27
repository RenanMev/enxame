//! O painel de alterações leva o trabalho adiante: commit, push, PR, comentários
//! no diff e abrir no editor. Cada passo só acontece com um clique da pessoa.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui::{
    actions, div, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, KeyBinding,
    SharedString, Subscription, Task as Job, Window,
};
use gpui_component::{
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    IconName,
};
use gpui_kit_assets::IconName as Lucide;

use super::{theme::*, widgets::*, workspace::*};
use crate::{
    delivery::{self, Anchor, Next, Note, Pending, PrLook, Repo},
    flow::model::Kind,
    git, harness,
    store::Task,
    term::{Delivery, Status, TerminalView},
};

actions!(enxame, [CommitChanges, OpenInEditor]);

pub fn bind_keys(cx: &mut App) {
    let ws = Some("Workspace");
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-g", CommitChanges, ws),
        KeyBinding::new("ctrl-shift-y", OpenInEditor, ws),
    ]);
}

/// De quanto em quanto tempo o `gh` é consultado de novo com o painel aberto.
const PR_AGE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Commit,
    Push,
    CreatePr,
    Send,
}

struct Cached {
    branch: String,
    look: PrLook,
    at: Instant,
    asking: bool,
}

enum Form {
    Commit {
        branch: String,
        pending: Vec<Pending>,
        message: Entity<TextareaState>,
    },
    Pr {
        branch: String,
        base: Option<String>,
        title: Entity<InputState>,
        body: Entity<TextareaState>,
    },
}

struct OpenForm {
    task: i64,
    form: Form,
    _sub: Subscription,
}

/// Um comentário sendo escrito ou editado.
struct Draft {
    task: i64,
    file: String,
    anchor: Anchor,
    id: Option<u64>,
    input: Entity<TextareaState>,
    _sub: Subscription,
}

#[derive(Default)]
pub struct Entrega {
    repo: Option<(i64, Result<Repo, SharedString>)>,
    repo_job: Option<(i64, Job<()>)>,
    pr: HashMap<i64, Cached>,
    form: Option<OpenForm>,
    busy: HashMap<i64, Step>,
    errors: HashMap<i64, SharedString>,
    notes: HashMap<i64, Vec<Note>>,
    last_note: u64,
    draft: Option<Draft>,
}

impl Entrega {
    /// O banco reaproveita ids: o que era de um terminal removido não passa adiante.
    pub fn forget(&mut self, task: i64) {
        self.pr.remove(&task);
        self.busy.remove(&task);
        self.errors.remove(&task);
        self.notes.remove(&task);
        self.form.take_if(|f| f.task == task);
        self.draft.take_if(|d| d.task == task);
    }

    fn repo_of(&self, task: i64) -> Option<&Repo> {
        match &self.repo {
            Some((id, Ok(repo))) if *id == task => Some(repo),
            _ => None,
        }
    }

    fn look(&self, task: i64, repo: &Repo) -> PrLook {
        self.pr
            .get(&task)
            .filter(|c| Some(&c.branch) == repo.branch.as_ref())
            .map_or(PrLook::Unknown, |c| c.look.clone())
    }

    fn notes(&self, task: i64) -> &[Note] {
        self.notes.get(&task).map_or(&[], Vec::as_slice)
    }

    pub fn note_count(&self, task: i64, file: &str) -> usize {
        self.notes(task).iter().filter(|n| n.file == file).count()
    }

    /// Posição no diff do arquivo aberto → comentário que está nela.
    pub fn marks(&self, task: i64, file: &str, lines: &[git::DiffLine]) -> HashMap<usize, u64> {
        self.notes(task)
            .iter()
            .filter(|n| n.file == file)
            .filter_map(|n| Some((delivery::locate(lines, &n.anchor)?, n.id)))
            .collect()
    }

    /// Se o arquivo ainda tem algo fora de um commit.
    pub fn is_pending(&self, task: i64, path: &str) -> Option<bool> {
        Some(self.repo_of(task)?.pending.iter().any(|p| p.path == path))
    }
}

fn status_of(task: &Task) -> Result<Repo, SharedString> {
    delivery::status(&task.dir, task.base_commit.as_deref(), harness::login_path())
        .map_err(|e| format!("{e:#}").into())
}

impl Workspace {
    // ---- leitura ----

    /// Relê o git da tarefa à frente, se o painel está à vista.
    pub fn refresh_delivery(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.active_task().cloned().filter(|_| self.changes_open) else { return };
        let id = task.id;
        if self.delivery.repo_job.as_ref().is_some_and(|(t, _)| *t == id) {
            return;
        }
        let work = cx.background_spawn(async move { status_of(&task) });
        let job = cx.spawn(async move |this, cx| {
            let repo = work.await;
            this.update(cx, |this, cx| {
                this.delivery.repo_job = None;
                if let Ok(repo) = &repo {
                    this.ask_pr(id, repo, cx);
                }
                let next = Some((id, repo));
                if this.delivery.repo != next {
                    this.delivery.repo = next;
                    cx.notify();
                }
            })
            .ok();
        });
        self.delivery.repo_job = Some((id, job));
    }

    /// Depois de um passo, a leitura em andamento já está velha.
    fn reload_delivery(&mut self, task: i64, cx: &mut Context<Self>) {
        self.delivery.repo_job = None;
        self.refresh_totals(task, cx);
        if self.active == Some(task) {
            self.changes_job = None;
            self.refresh_changes(cx);
        }
        cx.notify();
    }

    fn ask_pr(&mut self, id: i64, repo: &Repo, cx: &mut Context<Self>) {
        let Some(branch) = repo.branch.clone().filter(|_| repo.on_remote && !repo.on_default)
        else {
            return;
        };
        let old = self.delivery.pr.get(&id).filter(|c| c.branch == branch);
        if old.is_some_and(|c| c.asking || c.at.elapsed() < PR_AGE) {
            return;
        }
        // Enquanto pergunta de novo, mostra o que já sabia.
        let look = old.map_or(PrLook::Unknown, |c| c.look.clone());
        let cached = Cached { branch: branch.clone(), look, at: Instant::now(), asking: true };
        self.delivery.pr.insert(id, cached);
        let Some(dir) = self.task(id).map(|t| t.dir.clone()) else { return };
        let asked = branch.clone();
        let work = cx.background_spawn(async move {
            match delivery::find_pr(&dir, &asked, harness::login_path()) {
                Ok(Some(pr)) => PrLook::Found(pr),
                Ok(None) => PrLook::Absent,
                Err(e) => PrLook::Failed(format!("{e:#}")),
            }
        });
        cx.spawn(async move |this, cx| {
            let look = work.await;
            this.update(cx, |this, cx| {
                if let Some(c) = this.delivery.pr.get_mut(&id).filter(|c| c.branch == branch) {
                    (c.look, c.at, c.asking) = (look, Instant::now(), false);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // ---- passos ----

    fn delivery_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active else { return };
        let Some(repo) = self.delivery.repo_of(id) else { return };
        match delivery::next(repo, &self.delivery.look(id, repo)) {
            Next::Commit => self.open_commit_form(window, cx),
            // O botão vai sumir ou mudar: com o foco nele, os atalhos parariam de valer.
            Next::Push => {
                self.focus_terminal(window, cx);
                self.push_branch(cx)
            }
            Next::OpenPr => self.open_pr_form(window, cx),
            Next::ViewPr(pr) => cx.open_url(&pr.url),
            Next::Checking | Next::Idle(_) => {}
        }
    }

    /// Ctrl Shift G: abre o painel com a mensagem do commit em foco.
    pub fn commit_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.active_task().cloned() else {
            self.say("Escolha um terminal para commitar.", false, cx);
            return;
        };
        self.page = Page::Task;
        if !self.changes_open {
            self.changes_open = true;
            self.changes_opened = Some(std::time::Instant::now());
        }
        self.refresh_changes(cx);
        let id = task.id;
        if let Some(OpenForm { task, form: Form::Commit { message, .. }, .. }) = &self.delivery.form
        {
            if *task == id {
                message.update(cx, |m, cx| m.focus(window, cx));
                return;
            }
        }
        let work = cx.background_spawn(async move { status_of(&task) });
        cx.spawn_in(window, async move |this, cx| {
            let repo = work.await;
            this.update_in(cx, |this, window, cx| {
                if this.active != Some(id) || this.modal.is_some() {
                    return;
                }
                let next = repo.as_ref().map(|r| delivery::next(r, &PrLook::Absent));
                match next {
                    Ok(Next::Commit) => {
                        this.delivery.repo = Some((id, repo));
                        this.open_commit_form(window, cx);
                    }
                    Ok(Next::Idle(why)) => this.say(why, false, cx),
                    Ok(_) => this.say("Nada para commitar.", false, cx),
                    Err(e) => this.say(e.clone(), true, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Um nome automático não diz nada sobre o que mudou.
    fn named_by_person(&self, task: &Task) -> bool {
        task.title != self.harness(&task.harness).name && !task.title.starts_with("Sessão ")
    }

    fn open_commit_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.active_task().cloned() else { return };
        let Some(repo) = self.delivery.repo_of(task.id) else { return };
        let Some(branch) = repo.branch.clone() else { return };
        let pending = repo.pending.clone();
        let own = self.named_by_person(&task);
        let text = delivery::suggest_message(own.then_some(task.title.as_str()), &pending);
        let message = cx.new(|cx| {
            TextareaState::new(window, cx).default_value(text).placeholder("Mensagem do commit")
        });
        let sub = cx.subscribe_in(&message, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { secondary: true, .. }) {
                this.commit_changes(window, cx);
            }
        });
        message.update(cx, |m, cx| m.focus(window, cx));
        self.delivery.errors.remove(&task.id);
        let form = Form::Commit { branch, pending, message };
        self.delivery.form = Some(OpenForm { task: task.id, form, _sub: sub });
        cx.notify();
    }

    fn open_pr_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.active_task().cloned() else { return };
        let Some(repo) = self.delivery.repo_of(task.id).cloned() else { return };
        let id = task.id;
        self.delivery.errors.remove(&id);
        let own = self.named_by_person(&task);
        let work = cx.background_spawn(async move {
            let title = own.then_some(task.title.as_str());
            let text = delivery::suggest_pr(&task.dir, &repo, title, harness::login_path());
            (repo, text)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (repo, (title, body)) = work.await;
            this.update_in(cx, |this, window, cx| {
                let Some(branch) = repo.branch.filter(|_| this.active == Some(id)) else { return };
                let title = cx.new(|cx| {
                    InputState::new(window, cx).default_value(title).placeholder("Título do PR")
                });
                let body = cx.new(|cx| {
                    TextareaState::new(window, cx).default_value(body).placeholder("Descrição")
                });
                let sub =
                    cx.subscribe_in(&body, window, |this, _, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::PressEnter { secondary: true, .. }) {
                            this.create_pr(window, cx);
                        }
                    });
                title.update(cx, |t, cx| t.focus(window, cx));
                let form = Form::Pr { branch, base: repo.default_branch, title, body };
                this.delivery.form = Some(OpenForm { task: id, form, _sub: sub });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.delivery.form.take() {
            self.delivery.errors.remove(&f.task);
        }
        self.focus_terminal(window, cx);
        cx.notify();
    }

    /// Marca a tarefa como ocupada; `false` se já havia um passo em andamento.
    fn start_step(&mut self, task: i64, step: Step, cx: &mut Context<Self>) -> bool {
        if self.delivery.busy.contains_key(&task) {
            return false;
        }
        self.delivery.busy.insert(task, step);
        self.delivery.errors.remove(&task);
        cx.notify();
        true
    }

    fn fail(&mut self, task: i64, why: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.delivery.errors.insert(task, why.into());
        cx.notify();
    }

    fn commit_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(OpenForm { task, form: Form::Commit { branch, pending, message }, .. }) =
            &self.delivery.form
        else {
            return;
        };
        let (id, branch, message) = (*task, branch.clone(), message.read(cx).value().to_string());
        let seen = pending.clone();
        let Some(dir) = self.task(id).map(|t| t.dir.clone()) else { return };
        if !self.start_step(id, Step::Commit, cx) {
            return;
        }
        let work = cx.background_spawn(async move {
            delivery::commit(&dir, &message, &branch, &seen, harness::login_path())
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| {
                this.delivery.busy.remove(&id);
                match done {
                    Ok(()) => {
                        if this.delivery.form.as_ref().is_some_and(|f| f.task == id) {
                            this.close_form(window, cx);
                        }
                        this.say("Commit feito.", false, cx);
                    }
                    Err(e) => this.fail(id, format!("{e:#}"), cx),
                }
                this.reload_delivery(id, cx);
            })
            .ok();
        })
        .detach();
    }

    fn push_branch(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.active_task().cloned() else { return };
        let id = task.id;
        let Some(branch) = self.delivery.repo_of(id).and_then(|r| r.branch.clone()) else { return };
        if !self.start_step(id, Step::Push, cx) {
            return;
        }
        let work = cx.background_spawn(async move {
            delivery::push(&task.dir, &branch, harness::login_path())
        });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            this.update(cx, |this, cx| {
                this.delivery.busy.remove(&id);
                match done {
                    Ok(to) => {
                        // A branch acabou de chegar lá: vale perguntar pelo PR de novo.
                        this.delivery.pr.remove(&id);
                        this.say(format!("Enviado para {to}."), false, cx);
                    }
                    Err(e) => this.fail(id, format!("{e:#}"), cx),
                }
                this.reload_delivery(id, cx);
            })
            .ok();
        })
        .detach();
    }

    fn create_pr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(OpenForm { task, form: Form::Pr { branch, base, title, body }, .. }) =
            &self.delivery.form
        else {
            return;
        };
        let (id, branch, base) = (*task, branch.clone(), base.clone());
        let title = title.read(cx).value().to_string();
        let body = body.read(cx).value().to_string();
        let Some(dir) = self.task(id).map(|t| t.dir.clone()) else { return };
        if !self.start_step(id, Step::CreatePr, cx) {
            return;
        }
        let head = branch.clone();
        let work = cx.background_spawn(async move {
            let path = harness::login_path();
            delivery::create_pr(&dir, &title, &body, &head, base.as_deref(), path)
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| {
                this.delivery.busy.remove(&id);
                match done {
                    Ok(pr) => {
                        if this.delivery.form.as_ref().is_some_and(|f| f.task == id) {
                            this.close_form(window, cx);
                        }
                        this.say(format!("PR #{} criado.", pr.number), false, cx);
                        let look = PrLook::Found(pr);
                        let cached = Cached { branch, look, at: Instant::now(), asking: false };
                        this.delivery.pr.insert(id, cached);
                    }
                    Err(e) => this.fail(id, format!("{e:#}"), cx),
                }
                this.reload_delivery(id, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Esc fecha o que estiver aberto no painel.
    pub fn escape_delivery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.delivery.draft.take().is_some() {
            self.focus_terminal(window, cx);
            cx.notify();
        } else if self.delivery.form.is_some() {
            self.close_form(window, cx);
        }
    }

    // ---- comentários ----

    pub fn comment_line(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active else { return };
        let Some(file) = self.changes.selected.clone() else { return };
        let marked = self.delivery.marks(id, &file, &self.changes.lines).get(&index).copied();
        match marked {
            Some(note) => self.edit_note(note, window, cx),
            None => {
                let Some(anchor) = self.changes.lines.get(index).and_then(delivery::anchor) else {
                    return;
                };
                self.open_draft(id, file, anchor, None, String::new(), window, cx);
            }
        }
    }

    fn edit_note(&mut self, note: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active else { return };
        let Some(n) = self.delivery.notes(id).iter().find(|n| n.id == note).cloned() else {
            return;
        };
        self.open_draft(id, n.file, n.anchor, Some(note), n.text, window, cx);
    }

    fn open_draft(
        &mut self,
        task: i64,
        file: String,
        anchor: Anchor,
        id: Option<u64>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Um comentário já começado fica guardado.
        self.save_note(window, cx);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(text)
                .placeholder("O que o agente deve mudar aqui?")
        });
        let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { secondary: true, .. }) {
                this.save_note(window, cx);
            }
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        self.delivery.draft = Some(Draft { task, file, anchor, id, input, _sub: sub });
        cx.notify();
    }

    /// Salvar um comentário vazio é apagá-lo.
    fn save_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.delivery.draft.take() else { return };
        let text = draft.input.read(cx).value().trim().to_string();
        let notes = self.delivery.notes.entry(draft.task).or_default();
        match draft.id {
            Some(id) if text.is_empty() => notes.retain(|n| n.id != id),
            Some(id) => {
                if let Some(n) = notes.iter_mut().find(|n| n.id == id) {
                    n.text = text;
                }
            }
            None if !text.is_empty() => {
                self.delivery.last_note += 1;
                let note = Note {
                    id: self.delivery.last_note,
                    file: draft.file,
                    anchor: draft.anchor,
                    text,
                };
                notes.push(note);
            }
            None => {}
        }
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn delete_note(&mut self, note: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active else { return };
        if let Some(notes) = self.delivery.notes.get_mut(&id) {
            notes.retain(|n| n.id != note);
        }
        self.delivery.draft.take_if(|d| d.id == Some(note));
        self.focus_terminal(window, cx);
        cx.notify();
    }

    /// Se a etapa do fluxo aberto conversa com um agente, e não com um shell.
    pub fn is_agent_step(&self, step: crate::flow::model::StepId) -> bool {
        self.active
            .and_then(|id| self.runs.get(&id)?.run.flow.step(step))
            .is_some_and(|s| matches!(s.kind, Kind::Agent | Kind::Join))
    }

    /// Para onde vão os comentários, ou o que a pessoa precisa fazer antes.
    fn review_target(&self, task: i64, cx: &App) -> Result<Entity<TerminalView>, &'static str> {
        const CLOSED: &str = "O agente está fechado. Abra o agente e envie de novo; \
                              os comentários continuam aqui.";
        let set = self.terminals.get(&task);
        let view = if let Some(live) = self.runs.get(&task) {
            // Num fluxo há vários agentes: vale a aba que a pessoa está vendo.
            set.filter(|_| !live.overview)
                .and_then(|s| s.tabs.get(s.active))
                .filter(|tab| {
                    tab.step
                        .and_then(|s| live.run.flow.step(s))
                        .is_some_and(|s| matches!(s.kind, Kind::Agent | Kind::Join))
                })
                .map(|tab| tab.view.clone())
                .ok_or("Abra a aba do agente que deve receber os comentários e envie de novo.")?
        } else if self.task(task).is_some_and(|t| t.harness == harness::TERMINAL) {
            // Num shell, o texto colado seria executado.
            return Err("Este terminal é um shell, não um agente: não há a quem enviar.");
        } else {
            set.and_then(|s| s.tabs.iter().find(|t| t.agent))
                .map(|t| t.view.clone())
                .ok_or(CLOSED)?
        };
        if matches!(view.read(cx).status(), Status::Exited(_)) {
            return Err(CLOSED);
        }
        Ok(view)
    }

    fn send_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.active_task().cloned() else { return };
        let id = task.id;
        let chosen = match self.review_target(id, cx) {
            Ok(view) => view.entity_id(),
            Err(why) => return self.fail(id, why, cx),
        };
        let mut notes = self.delivery.notes(id).to_vec();
        if notes.is_empty() || !self.start_step(id, Step::Send, cx) {
            return;
        }
        notes.sort_by(|a, b| (&a.file, a.anchor.line).cmp(&(&b.file, b.anchor.line)));
        // O número da linha é o de agora, não o de quando o comentário foi escrito.
        let work = cx.background_spawn(async move {
            let base = base_of(&task);
            let files = git::changes(&task.dir, &base).unwrap_or_default();
            let mut diffs: HashMap<String, Vec<git::DiffLine>> = HashMap::new();
            notes
                .into_iter()
                .map(|note| {
                    let lines = diffs.entry(note.file.clone()).or_insert_with(|| {
                        let file = files.iter().find(|f| f.path == note.file);
                        file.and_then(|f| git::file_diff(&task.dir, &base, f).ok())
                            .unwrap_or_default()
                    });
                    let now = delivery::locate(lines, &note.anchor)
                        .and_then(|i| delivery::anchor(&lines[i]))
                        .map(|a| a.line);
                    (note, now)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let notes = work.await;
            this.update_in(cx, |this, window, cx| {
                this.delivery.busy.remove(&id);
                cx.notify();
                let view = match this.review_target(id, cx) {
                    Ok(view) if view.entity_id() == chosen => view,
                    Ok(_) => {
                        return this.fail(id, "A aba mudou antes do envio. Envie de novo.", cx)
                    }
                    Err(why) => return this.fail(id, why, cx),
                };
                let text = delivery::review_message(&notes);
                match view.update(cx, |v, cx| v.deliver(&text, false, cx)) {
                    Delivery::Sent => {
                        // Só saem os que foram: o que se escreveu nesse meio-tempo fica.
                        if let Some(all) = this.delivery.notes.get_mut(&id) {
                            all.retain(|n| !notes.iter().any(|(sent, _)| sent == n));
                        }
                        this.say("Comentários enviados ao agente.", false, cx);
                        if this.active == Some(id) {
                            this.focus_terminal(window, cx);
                        }
                    }
                    Delivery::Asking => this.fail(
                        id,
                        "O agente está fazendo uma pergunta. Responda no terminal e envie de novo.",
                        cx,
                    ),
                    Delivery::Closed | Delivery::Unseen => {
                        this.fail(id, "O agente foi encerrado. Reabra e envie de novo.", cx)
                    }
                    Delivery::Draft => this.fail(
                        id,
                        "Há um texto digitado e não enviado no terminal. Envie ou apague e tente \
                         de novo.",
                        cx,
                    ),
                }
            })
            .ok();
        })
        .detach();
    }

    // ---- editor ----

    /// Sem arquivo, abre o primeiro que mudou. Sem linha, vai à primeira alteração.
    pub fn open_in_editor(
        &mut self,
        file: Option<String>,
        line: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.active_task().cloned() else {
            self.say("Escolha um terminal para abrir no editor.", false, cx);
            return;
        };
        let file = file.or_else(|| self.changes.selected.clone());
        let work = cx.background_spawn(async move {
            let base = base_of(&task);
            let files = git::changes(&task.dir, &base)?;
            let change = match &file {
                Some(path) => files.iter().find(|f| &f.path == path),
                None => files.iter().find(|f| f.kind != git::ChangeKind::Deleted),
            };
            let Some(path) = file.clone().or_else(|| change.map(|c| c.path.clone())) else {
                anyhow::bail!("Nada mudou ainda. Para abrir a pasta, use Ctrl Shift E.");
            };
            let line = line.or_else(|| {
                delivery::first_change(&git::file_diff(&task.dir, &base, change?).ok()?)
            });
            let preferred = ["VISUAL", "EDITOR"].map(|name| std::env::var(name).ok());
            delivery::open_in_editor(&task.dir, &path, line, &preferred, harness::login_path())
        });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            this.update(cx, |this, cx| match done {
                Ok(Some(file)) => cx.open_with_system(&file),
                Ok(None) => {}
                Err(e) => this.say(format!("{e:#}"), true, cx),
            })
            .ok();
        })
        .detach();
    }

    // ---- telas ----

    fn working_note(&self, task: i64, cx: &App) -> Option<gpui::Div> {
        (self.status(task, cx) == Some(Status::Working))
            .then(|| hint("O agente ainda está trabalhando; o que ele mudar depois fica de fora."))
    }

    fn error_box(&self, task: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = self.delivery.errors.get(&task)?.clone();
        Some(
            div()
                .flex_none()
                .flex()
                .items_start()
                .gap(px(4.))
                .pl(px(10.))
                .rounded(px(7.))
                .bg(removed_bg())
                .child(
                    div()
                        .id("erro-entrega")
                        .flex_1()
                        .min_w_0()
                        .max_h(px(120.))
                        .overflow_y_scroll()
                        .py(px(8.))
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .children(text.lines().enumerate().map(|(i, l)| {
                            div()
                                .when(i > 0, |d| d.font_family(MONO).text_size(px(11.)))
                                .child(l.to_string())
                        })),
                )
                .child(icon_button(
                    "dispensar-erro",
                    IconName::Close,
                    "Dispensar",
                    cx.listener(move |this, _, window, cx| {
                        this.delivery.errors.remove(&task);
                        this.focus_terminal(window, cx);
                        cx.notify();
                    }),
                ))
                .into_any_element(),
        )
    }

    /// O formulário de commit ou de PR, que toma o lugar do diff enquanto está aberto.
    pub fn render_delivery_form(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.delivery.form.as_ref().filter(|f| Some(f.task) == self.active)?;
        let id = open.task;
        let busy = self.delivery.busy.contains_key(&id);
        let cancel = quiet(
            "cancelar-entrega",
            "Cancelar",
            cx.listener(|this, _, window, cx| this.close_form(window, cx)),
        );
        let body = div()
            .id("formulario-entrega")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(14.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.));
        let (body, confirm) = match &open.form {
            Form::Commit { branch, pending, message } => {
                let count = match pending.len() {
                    1 => "Entra 1 arquivo".to_string(),
                    n => format!("Entram {n} arquivos"),
                };
                let on_default = self.delivery.repo_of(id).is_some_and(|r| r.on_default);
                let body = body
                    .child(title_of("Commitar em", branch))
                    .child(field_label(count))
                    .child(
                        div()
                            .id("entram")
                            .flex_1()
                            .min_h(px(44.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .children(pending.iter().map(|p| pending_row(p))),
                    )
                    .child(div().flex_none().child(Textarea::new(message).h(px(104.))))
                    .children(on_default.then(|| {
                        hint(
                            "Você está na branch principal. Commitar é possível, mas um PR \
                             precisa de outra branch.",
                        )
                    }))
                    .children(self.working_note(id, cx));
                let confirm = if busy {
                    off(primary("commitar", "Commitando…", |_, _, _| {}))
                } else {
                    primary(
                        "commitar",
                        "Commitar",
                        cx.listener(|this, _, window, cx| this.commit_changes(window, cx)),
                    )
                    .tooltip(tip("Commitar (Ctrl Enter)"))
                };
                (body, confirm)
            }
            Form::Pr { branch, base, title, body: description } => {
                let into = match base {
                    Some(base) => format!("{branch} → {base}"),
                    None => branch.clone(),
                };
                let body = body
                    .child(title_of("Abrir PR de", &into))
                    .child(field_label("Título"))
                    .child(div().flex_none().child(Input::new(title)))
                    .child(field_label("Descrição"))
                    .child(div().flex_none().child(Textarea::new(description).h(px(170.))));
                let confirm = if busy {
                    off(primary("criar-pr", "Criando PR…", |_, _, _| {}))
                } else {
                    primary(
                        "criar-pr",
                        "Criar PR",
                        cx.listener(|this, _, window, cx| this.create_pr(window, cx)),
                    )
                };
                (body, confirm)
            }
        };
        Some(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(body)
                .child(
                    footer()
                        .children(self.error_box(id, cx))
                        .child(div().flex().justify_end().gap(px(8.)).child(cancel).child(confirm)),
                )
                .into_any_element(),
        )
    }

    /// O rodapé do painel: o passo que vem agora e os comentários por enviar.
    pub fn render_delivery_footer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.active?;
        let repo = match &self.delivery.repo {
            Some((t, Ok(repo))) if *t == id => repo,
            // A lista já explica por que não há git.
            Some((t, Err(_))) if *t == id => return None,
            _ => return Some(footer().child(hint("Lendo o git…")).into_any_element()),
        };
        let look = self.delivery.look(id, repo);
        let next = delivery::next(repo, &look);
        let busy = self.delivery.busy.get(&id).copied();

        let notes = self.delivery.notes(id).len();
        let send = (notes > 0).then(|| {
            let label = match notes {
                _ if busy == Some(Step::Send) => "Enviando…".to_string(),
                1 => "Enviar 1 comentário".to_string(),
                n => format!("Enviar {n} comentários"),
            };
            let button = if busy.is_some() {
                off(secondary("enviar-comentarios", label, |_, _, _| {}))
            } else {
                secondary(
                    "enviar-comentarios",
                    label,
                    cx.listener(|this, _, window, cx| this.send_notes(window, cx)),
                )
            };
            button.w_full().justify_center()
        });

        let plural = |n: usize, one: &str, many: &str| {
            if n == 1 {
                format!("1 {one}")
            } else {
                format!("{n} {many}")
            }
        };
        let to = repo.remote.as_ref().map_or("ao remoto".into(), |r| format!("a {r}"));
        let (line, label): (Option<String>, Option<String>) = match &next {
            Next::Commit => (
                Some(plural(
                    repo.pending.len(),
                    "arquivo não commitado",
                    "arquivos não commitados",
                )),
                Some(if busy == Some(Step::Commit) { "Commitando…" } else { "Commitar" }.into()),
            ),
            Next::Push => (
                Some(format!(
                    "{} em {} para enviar {to}{}",
                    plural(repo.unpushed, "commit", "commits"),
                    repo.branch.as_deref().unwrap_or_default(),
                    if repo.on_default { ". Na branch principal não há PR a abrir." } else { "" }
                )),
                Some(if busy == Some(Step::Push) { "Enviando…" } else { "Enviar branch" }.into()),
            ),
            Next::OpenPr => (
                Some(match &look {
                    PrLook::Failed(why) => why.lines().next().unwrap_or_default().to_string(),
                    _ => format!("Branch enviada {to}, ainda sem PR"),
                }),
                Some("Abrir PR".into()),
            ),
            Next::ViewPr(pr) => (
                Some(match pr.state.as_str() {
                    "MERGED" => format!("PR #{} já juntado", pr.number),
                    _ => format!("PR #{} aberto", pr.number),
                }),
                Some("Ver PR".into()),
            ),
            Next::Checking => (None, Some("Procurando PR…".into())),
            Next::Idle(why) => (Some(why.clone()), None),
        };

        let action = label.map(|label| {
            let button = if busy.is_some() || next == Next::Checking {
                off(primary("passo", label, |_, _, _| {}))
            } else {
                primary(
                    "passo",
                    label,
                    cx.listener(|this, _, window, cx| this.delivery_main(window, cx)),
                )
                .when(next == Next::Commit, |b| b.tooltip(tip("Commitar (Ctrl Shift G)")))
            };
            button.w_full().justify_center()
        });
        // Com mudanças novas, o PR que já existe continua a um clique.
        let seen = match (&next, &look) {
            (Next::Commit | Next::Push, PrLook::Found(pr)) => {
                let url = pr.url.clone();
                Some(
                    quiet("ver-pr", format!("Ver PR #{}", pr.number), move |_, _, cx| {
                        cx.open_url(&url)
                    })
                    .w_full()
                    .justify_center(),
                )
            }
            _ => None,
        };
        let working =
            matches!(next, Next::Commit | Next::Push).then(|| self.working_note(id, cx)).flatten();

        Some(
            footer()
                .children(self.error_box(id, cx))
                .children(send)
                .children(line.map(hint))
                .children(working)
                .children(action)
                .children(seen)
                .into_any_element(),
        )
    }

    /// Acima do diff: o comentário sendo escrito e os que perderam a linha.
    pub fn render_notes(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.active?;
        if let Some(draft) = self.delivery.draft.as_ref().filter(|d| d.task == id) {
            let removed = if draft.anchor.removed { " (removida)" } else { "" };
            let title = format!("{}:{}{removed}", draft.file, draft.anchor.line);
            let note = draft.id;
            return Some(
                div()
                    .flex_none()
                    .mx(px(8.))
                    .mt(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(MONO)
                            .text_size(px(11.5))
                            .text_color(muted())
                            .child(title),
                    )
                    .child(Textarea::new(&draft.input).h(px(64.)))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(4.))
                            .children(note.map(|note| {
                                quiet(
                                    "apagar-comentario",
                                    "Apagar",
                                    cx.listener(move |this, _, window, cx| {
                                        this.delete_note(note, window, cx)
                                    }),
                                )
                            }))
                            .child(div().flex_1())
                            .child(quiet(
                                "cancelar-comentario",
                                "Cancelar",
                                cx.listener(|this, _, window, cx| {
                                    this.delivery.draft = None;
                                    this.focus_terminal(window, cx);
                                    cx.notify();
                                }),
                            ))
                            .child(
                                secondary(
                                    "salvar-comentario",
                                    "Salvar",
                                    cx.listener(|this, _, window, cx| this.save_note(window, cx)),
                                )
                                .tooltip(tip("Salvar (Ctrl Enter)")),
                            ),
                    )
                    .into_any_element(),
            );
        }

        // Sem linha no diff não há marca: estes precisam aparecer em algum lugar.
        let files = match &self.changes.files {
            Some(Ok(files)) => files,
            _ => return None,
        };
        let selected = self.changes.selected.as_deref();
        let lost: Vec<&Note> = self
            .delivery
            .notes(id)
            .iter()
            .filter(|n| {
                !files.iter().any(|f| f.path == n.file)
                    || (selected == Some(n.file.as_str())
                        && delivery::locate(&self.changes.lines, &n.anchor).is_none())
            })
            .collect();
        if lost.is_empty() {
            return None;
        }
        let rows = lost.into_iter().map(|n| {
            let note = n.id;
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .text_size(px(12.))
                        .child(div().truncate().child(n.text.replace('\n', " ")))
                        .child(
                            div().truncate().text_color(coral()).text_size(px(11.)).child(format!(
                                "{}:{} não está mais no diff",
                                n.file, n.anchor.line
                            )),
                        ),
                )
                .child(
                    icon_button(
                        ("editar-comentario", note),
                        Lucide::SquarePen,
                        "Editar comentário",
                        cx.listener(move |this, _, window, cx| this.edit_note(note, window, cx)),
                    )
                    .tab_index(0)
                    .focus_visible(ring),
                )
                .child(
                    icon_button(
                        ("apagar-comentario", note),
                        Lucide::Trash,
                        "Apagar comentário",
                        cx.listener(move |this, _, window, cx| this.delete_note(note, window, cx)),
                    )
                    .tab_index(0)
                    .focus_visible(ring),
                )
        });
        Some(
            div()
                .id("comentarios-soltos")
                .flex_none()
                .max_h(px(96.))
                .overflow_y_scroll()
                .mx(px(8.))
                .mt(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(rows)
                .into_any_element(),
        )
    }
}

fn footer() -> gpui::Div {
    div().flex_none().border_t_1().border_color(line()).p(px(10.)).flex().flex_col().gap(px(8.))
}

fn hint(text: impl Into<SharedString>) -> gpui::Div {
    div().flex_none().text_size(px(12.)).line_height(px(17.)).text_color(muted()).child(text.into())
}

fn title_of(verb: &str, what: &str) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .flex_col()
        .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(verb.to_string()))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family(MONO)
                .text_size(px(12.))
                .text_color(muted())
                .child(what.to_string()),
        )
}

fn pending_row(p: &Pending) -> gpui::Div {
    let color = match p.code {
        'A' => green(),
        'D' => coral(),
        _ => muted(),
    };
    div()
        .flex_none()
        .h(px(22.))
        .flex()
        .items_center()
        .gap(px(10.))
        .text_size(px(12.))
        .child(div().w(px(10.)).font_family(MONO).text_color(color).child(p.code.to_string()))
        .child(div().flex_1().min_w_0().truncate().child(p.path.clone()))
}

/// Um botão ocupado ou à espera: apagado e sem resposta.
fn off(button: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    button.opacity(0.5).cursor_default()
}
