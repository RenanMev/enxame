//! O desenho de um fluxo: etapas, ligações e as regras dos caminhos paralelos.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::harness::Harness;

pub type StepId = u32;

/// Largura de uma etapa no quadro e espaço padrão entre duas.
pub const WIDTH: f32 = 232.;
pub const GAP: f32 = 72.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Start,
    Agent,
    Command,
    Human,
    Join,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exit {
    Next,
    Ok,
    No,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Step {
    pub id: StepId,
    pub kind: Kind,
    pub name: String,
    /// Instrução do agente, comando do terminal ou o que a pessoa deve conferir.
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub links: BTreeMap<Exit, Vec<StepId>>,
    /// Quem trabalha nela; em Juntar, quem resolve conflitos.
    pub harness: String,
    pub model: String,
    /// Reutiliza a conversa desta etapa anterior, enquanto o terminal estiver aberto.
    pub conversation_from: Option<StepId>,
    pub skills: Vec<String>,
    /// Uma revisão aprova ou pede ajustes, em vez de só terminar.
    pub review: bool,
    pub writes: bool,
    /// Quantas vezes pode devolver antes de chamar a pessoa.
    pub max_returns: u32,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            id: 0,
            kind: Kind::Agent,
            name: String::new(),
            text: String::new(),
            x: 0.,
            y: 0.,
            links: BTreeMap::new(),
            harness: "claude".into(),
            model: String::new(),
            conversation_from: None,
            skills: vec![],
            review: false,
            writes: true,
            max_returns: 3,
        }
    }
}

impl Step {
    pub fn new(id: StepId, kind: Kind, x: f32, y: f32) -> Self {
        let name = match kind {
            Kind::Start => "Tarefa",
            Kind::Agent => "Novo agente",
            Kind::Command => "Testes",
            Kind::Human => "Conferir",
            Kind::Join => "Juntar",
        };
        let text = if kind == Kind::Command { "npm test" } else { "" };
        Self { id, kind, name: name.into(), text: text.into(), x, y, ..Default::default() }
    }

    pub fn exits(&self) -> &'static [Exit] {
        match self.kind {
            Kind::Start | Kind::Join => &[Exit::Next],
            Kind::Agent if !self.review => &[Exit::Next],
            _ => &[Exit::Ok, Exit::No],
        }
    }

    pub fn exit_label(&self, exit: Exit) -> &'static str {
        match (self.kind, exit) {
            (Kind::Start, _) => "Começa",
            (Kind::Join, _) => "Juntou",
            (Kind::Command, Exit::Ok) => "Passou",
            (Kind::Command, Exit::No) => "Falhou",
            (_, Exit::Next) => "Terminou",
            (_, Exit::Ok) => "Aprovado",
            (_, Exit::No) => "Pede ajustes",
        }
    }

    pub fn targets(&self, exit: Exit) -> &[StepId] {
        self.links.get(&exit).map_or(&[], |v| v.as_slice())
    }

    /// Só as ligações de saídas que a etapa tem hoje; as outras ficam guardadas.
    fn live_links(&self) -> impl Iterator<Item = (Exit, &[StepId])> {
        self.exits().iter().map(|e| (*e, self.targets(*e)))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub name: String,
    pub steps: Vec<Step>,
    /// Se um agente pode mandar executar este fluxo por conta própria.
    #[serde(default)]
    pub agents: bool,
    /// Só no Ralph: quantas tentativas cabem no total, contando a primeira. Sem valor, é
    /// um fluxo comum e quem limita a volta é o `max_returns` de cada etapa.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempts: Option<u32>,
    /// Só no Ralph: quanto o agente e o teste podem trabalhar, somados. A espera pela pessoa
    /// não conta. Sem valor, é um Ralph de antes do prazo existir.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
}

pub const MAX_ATTEMPTS: u32 = 20;
pub const MAX_MINUTES: u32 = 24 * 60;
pub const DEFAULT_MINUTES: u32 = 60;

/// O prazo seguinte no editor: de 5 em 5 minutos, sem sair do que é aceito. Um Ralph sem
/// prazo ganha o de um novo.
pub fn step_minutes(now: Option<u32>, more: bool) -> u32 {
    let Some(now) = now else { return DEFAULT_MINUTES };
    let next = if more { (now / 5 + 1) * 5 } else { now.saturating_sub(1) / 5 * 5 };
    next.clamp(1, MAX_MINUTES)
}

/// Um caminho paralelo. Vazio é o tronco; cada divisão acrescenta `/etapa.saída.número`.
pub type Lane = String;

pub fn parent_lane(lane: &str) -> &str {
    lane.rfind('/').map_or("", |at| &lane[..at])
}

pub fn child_lane(lane: &str, step: StepId, exit: Exit, index: usize) -> Lane {
    let exit = match exit {
        Exit::Next => 'n',
        Exit::Ok => 'o',
        Exit::No => 'x',
    };
    format!("{lane}/{step}.{exit}.{}", index + 1)
}

/// "caminho 2.1" para mostrar; vazio no tronco.
pub fn lane_label(lane: &str) -> String {
    if lane.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = lane.split('/').skip(1).filter_map(|p| p.rsplit('.').next()).collect();
    format!("caminho {}", parts.join("."))
}

/// Os caminhos que nasceram na mesma divisão deste.
fn split_prefix(lane: &str) -> &str {
    lane.rfind('.').map_or("", |at| &lane[..=at])
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    Empty,
    /// Liga caminhos paralelos sem uma etapa Juntar.
    Crossed(StepId),
    /// Um caminho paralelo acaba sem chegar a um Juntar.
    Open(StepId),
    /// Dá voltas sem nenhuma devolução que as limite.
    Endless(StepId),
    Loose(Vec<StepId>),
    NoText(StepId),
    Conversation(StepId),
    /// Um Ralph com um teto de tentativas que não existe.
    Attempts,
    /// Um Ralph com um prazo que não existe.
    Minutes,
    /// Um Ralph que deixou de ser um agente e um teste.
    Shape,
}

impl Problem {
    pub fn step(&self) -> Option<StepId> {
        match self {
            Self::Empty | Self::Attempts | Self::Minutes | Self::Shape => None,
            Self::Crossed(s)
            | Self::Open(s)
            | Self::Endless(s)
            | Self::NoText(s)
            | Self::Conversation(s) => Some(*s),
            Self::Loose(all) => all.first().copied(),
        }
    }

    /// Uma etapa solta é só ignorada; o resto impede o fluxo de começar.
    pub fn blocks(&self) -> bool {
        !matches!(self, Self::Loose(_))
    }

    pub fn text(&self, flow: &Flow) -> String {
        let name = |id: &StepId| flow.step(*id).map_or("", |s| s.name.as_str());
        match self {
            Self::Empty => "Ligue a tarefa a pelo menos uma etapa.".into(),
            Self::Crossed(s) => {
                format!("“{}” liga caminhos paralelos sem uma etapa Juntar.", name(s))
            }
            Self::Open(s) => {
                format!("O caminho de “{}” não chega a uma etapa Juntar.", name(s))
            }
            Self::Endless(s) => format!("“{}” está numa volta que nunca termina.", name(s)),
            Self::NoText(s) => format!("Falta o comando de “{}”.", name(s)),
            Self::Conversation(s) => format!(
                "Confira a conversa de “{}”: escolha uma etapa anterior no mesmo caminho, com o \
                 mesmo agente e modelo, ou Nova conversa.",
                name(s)
            ),
            Self::Attempts => format!("Escolha de 1 a {MAX_ATTEMPTS} tentativas no total."),
            Self::Minutes => format!("Escolha um prazo de 1 a {MAX_MINUTES} minutos."),
            Self::Shape => "Um Ralph é a tarefa, um agente que altera arquivos e um teste que \
                            devolve para ele. Para outras etapas, crie um fluxo comum."
                .into(),
            Self::Loose(all) if all.len() == 1 => {
                format!("“{}” não está ligada ao fluxo.", name(&all[0]))
            }
            Self::Loose(all) => format!("{} etapas não estão ligadas ao fluxo.", all.len()),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Analysis {
    pub lanes: BTreeMap<StepId, Lane>,
    pub problems: Vec<Problem>,
}

impl Flow {
    pub fn empty(name: &str) -> Self {
        Self {
            name: name.into(),
            steps: vec![Step::new(1, Kind::Start, 0., 40.)],
            ..Default::default()
        }
    }

    pub fn step(&self, id: StepId) -> Option<&Step> {
        self.steps.iter().find(|s| s.id == id)
    }

    pub fn step_mut(&mut self, id: StepId) -> Option<&mut Step> {
        self.steps.iter_mut().find(|s| s.id == id)
    }

    pub fn start(&self) -> Option<&Step> {
        self.steps.iter().find(|s| s.kind == Kind::Start)
    }

    pub fn next_id(&self) -> StepId {
        self.steps.iter().map(|s| s.id).max().unwrap_or(0) + 1
    }

    /// Só percorre uma sequência inequívoca, sem atravessar divisões nem junções.
    /// Devoluções não são predecessoras: elas retomam uma conversa já existente.
    pub fn conversation_sources(&self, id: StepId) -> Vec<StepId> {
        let Some(target) = self.step(id).filter(|s| s.kind == Kind::Agent) else {
            return vec![];
        };
        let mut found = vec![];
        let mut seen = BTreeSet::from([id]);
        let mut at = id;
        loop {
            let parents: Vec<_> = self
                .steps
                .iter()
                .flat_map(|s| {
                    s.live_links()
                        .filter(move |(exit, targets)| *exit != Exit::No && targets.contains(&at))
                        .map(move |(_, targets)| (s, targets.len()))
                })
                .collect();
            let [(parent, 1)] = parents.as_slice() else { break };
            if !seen.insert(parent.id) || matches!(parent.kind, Kind::Start | Kind::Join) {
                break;
            }
            if parent.kind == Kind::Agent
                && parent.harness == target.harness
                && parent.model.trim() == target.model.trim()
            {
                found.push(parent.id);
            }
            at = parent.id;
        }
        found
    }

    pub fn conversation_root(&self, id: StepId) -> StepId {
        let mut at = id;
        let mut seen = BTreeSet::new();
        while seen.insert(at) {
            let Some(from) = self.step(at).and_then(|s| s.conversation_from) else { break };
            at = from;
        }
        at
    }

    pub fn conversation_label(&self, step: &Step) -> String {
        match step.conversation_from {
            Some(from) => format!(
                "Continua de {}",
                self.step(from).map_or("etapa removida", |s| s.name.as_str())
            ),
            None => "Nova conversa".into(),
        }
    }

    /// Percorre o fluxo uma vez e diz em que caminho cada etapa roda. Cada divisão
    /// abre caminhos; só uma etapa Juntar os fecha.
    pub fn analyze(&self) -> Analysis {
        let mut out = Analysis::default();
        let Some(start) = self.start() else {
            out.problems.push(Problem::Empty);
            return out;
        };
        if start.targets(Exit::Next).is_empty() {
            out.problems.push(Problem::Empty);
        }
        let mut crossed = BTreeSet::new();
        // Todos os caminhos de uma divisão precisam fechar no mesmo Juntar.
        let mut closes: BTreeMap<String, StepId> = BTreeMap::new();
        out.lanes.insert(start.id, String::new());
        let mut queue = VecDeque::from([start.id]);
        while let Some(id) = queue.pop_front() {
            let Some(step) = self.step(id) else { continue };
            let lane = out.lanes[&id].clone();
            for (exit, targets) in step.live_links() {
                if targets.is_empty() && exit != Exit::No && !lane.is_empty() {
                    out.problems.push(Problem::Open(id));
                }
                for (i, to) in targets.iter().enumerate() {
                    let Some(target) = self.step(*to) else { continue };
                    let mut next = if targets.len() > 1 {
                        child_lane(&lane, id, exit, i)
                    } else {
                        lane.clone()
                    };
                    if target.kind == Kind::Join && !next.is_empty() {
                        let split = split_prefix(&next).to_string();
                        if *closes.entry(split).or_insert(*to) != *to {
                            crossed.insert(id);
                        }
                        next = parent_lane(&next).to_string();
                    }
                    match out.lanes.get(to) {
                        None => {
                            out.lanes.insert(*to, next);
                            queue.push_back(*to);
                        }
                        Some(known) if *known != next => {
                            crossed.insert(id);
                        }
                        _ => {}
                    }
                }
            }
        }
        out.problems.extend(crossed.into_iter().map(Problem::Crossed));
        out.problems.extend(self.endless(&out.lanes).map(Problem::Endless));
        for s in &self.steps {
            if let Some(from) = s.conversation_from {
                if !self.conversation_sources(s.id).contains(&from) {
                    out.problems.push(Problem::Conversation(s.id));
                }
            }
            if s.kind == Kind::Command && s.text.trim().is_empty() && out.lanes.contains_key(&s.id)
            {
                out.problems.push(Problem::NoText(s.id));
            }
        }
        let loose: Vec<_> =
            self.steps.iter().map(|s| s.id).filter(|id| !out.lanes.contains_key(id)).collect();
        if !loose.is_empty() {
            out.problems.push(Problem::Loose(loose));
        }
        if let Some(attempts) = self.attempts {
            if !(1..=MAX_ATTEMPTS).contains(&attempts) {
                out.problems.push(Problem::Attempts);
            }
            if self.minutes.is_some_and(|m| !(1..=MAX_MINUTES).contains(&m)) {
                out.problems.push(Problem::Minutes);
            }
            if !self.is_agent_and_test() {
                out.problems.push(Problem::Shape);
            }
        }
        out
    }

    /// Tarefa, um agente que escreve e um comando que devolve para ele e, se passar, encerra.
    fn is_agent_and_test(&self) -> bool {
        let only = |kind| {
            let mut all = self.steps.iter().filter(move |s| s.kind == kind);
            all.next().filter(|_| all.next().is_none())
        };
        let (Some(start), Some(agent), Some(test)) =
            (only(Kind::Start), only(Kind::Agent), only(Kind::Command))
        else {
            return false;
        };
        self.steps.len() == 3
            && agent.writes
            && !agent.review
            && start.targets(Exit::Next) == [agent.id]
            && agent.targets(Exit::Next) == [test.id]
            && test.targets(Exit::Ok).is_empty()
            && test.targets(Exit::No) == [agent.id]
    }

    /// Tira as etapas sem entrada ou sem saída até não sobrar nenhuma; o que resta é uma volta.
    /// Devoluções não contam porque têm limite.
    fn endless(&self, reached: &BTreeMap<StepId, Lane>) -> Option<StepId> {
        let mut left: BTreeSet<StepId> = reached.keys().copied().collect();
        loop {
            let fed: BTreeSet<StepId> = left
                .iter()
                .filter_map(|id| self.step(*id))
                .flat_map(|s| s.live_links().filter(|(e, _)| *e != Exit::No))
                .flat_map(|(_, t)| t.iter().copied())
                .collect();
            let before = left.len();
            let leads = |id: &StepId| {
                self.step(*id).is_some_and(|s| {
                    s.live_links().any(|(e, t)| e != Exit::No && t.iter().any(|t| left.contains(t)))
                })
            };
            left = left.iter().copied().filter(|id| fed.contains(id) && leads(id)).collect();
            if left.is_empty() {
                return None;
            }
            if left.len() == before {
                return left.first().copied();
            }
        }
    }

    /// O que impede o fluxo de começar.
    pub fn blocker(&self) -> Option<Problem> {
        self.analyze().problems.into_iter().find(Problem::blocks)
    }

    /// Por que este fluxo não pode começar com este pedido.
    pub fn refuses(&self, request: &str) -> Option<String> {
        if request.trim().is_empty() {
            return Some("Escreva a tarefa: é o pedido que todas as etapas recebem.".into());
        }
        self.blocker().map(|p| format!("{} Corrija em Fluxos.", p.text(self)))
    }

    /// Um Ralph só pode ter um controlador: não começa com um agente que já repete sozinho.
    /// Num fluxo comum ele pode trabalhar, porque ali ninguém mais repete a tarefa.
    pub fn rival_loop(&self, harness: impl Fn(&str) -> Harness) -> Option<String> {
        self.attempts?;
        let agents = self.steps.iter().filter(|s| s.kind == Kind::Agent);
        let rival = agents.map(|s| harness(&s.harness)).find(|h| h.own_loop)?;
        Some(format!(
            "{} já repete sozinho, como está em Agentes, e um Ralph repetiria por cima. Escolha \
             outro agente ou use um fluxo comum.",
            rival.name
        ))
    }

    fn crossings(&self) -> usize {
        self.analyze().problems.iter().filter(|p| matches!(p, Problem::Crossed(_))).count()
    }

    /// Aplica a mudança só se ela não misturar caminhos paralelos.
    fn try_edit(&mut self, edit: impl FnOnce(&mut Flow)) -> Result<(), String> {
        let mut copy = self.clone();
        edit(&mut copy);
        if copy.crossings() > self.crossings() {
            return Err("Caminhos paralelos só se encontram numa etapa Juntar, e uma devolução \
                        não pode sair do próprio caminho."
                .into());
        }
        *self = copy;
        Ok(())
    }

    pub fn link(&mut self, from: StepId, exit: Exit, to: StepId) -> Result<(), String> {
        if from == to {
            return Err("Uma etapa não pode ligar nela mesma.".into());
        }
        if self.step(to).is_none_or(|s| s.kind == Kind::Start) {
            return Err("A tarefa só começa o fluxo. Ligue a outra etapa.".into());
        }
        self.try_edit(|f| f.put(from, exit, to))
    }

    fn put(&mut self, from: StepId, exit: Exit, to: StepId) {
        let Some(step) = self.step_mut(from) else { return };
        let list = step.links.entry(exit).or_default();
        // Uma devolução vai para um lugar só.
        if exit == Exit::No {
            list.clear();
        }
        if !list.contains(&to) {
            list.push(to);
        }
    }

    pub fn unlink(&mut self, from: StepId, exit: Exit, to: StepId) {
        if let Some(list) = self.step_mut(from).and_then(|s| s.links.get_mut(&exit)) {
            list.retain(|t| *t != to);
        }
    }

    fn free_spot(&self, x: f32, mut y: f32) -> (f32, f32) {
        let hits = |y: f32| {
            self.steps.iter().any(|s| {
                (s.x - x).abs() < WIDTH + 20. && y < s.y + height(s) + 20. && y + 150. > s.y
            })
        };
        while hits(y) {
            y += 60.;
        }
        (x, y)
    }

    /// Cria uma etapa, ligada a `from` quando houver.
    pub fn add(
        &mut self,
        kind: Kind,
        from: Option<(StepId, Exit)>,
        at: Option<(f32, f32)>,
    ) -> Result<StepId, String> {
        let origin = from.and_then(|(id, _)| self.step(id));
        let (x, y) = at.unwrap_or_else(|| match origin {
            Some(s) => self.free_spot(s.x + WIDTH + GAP, s.y),
            None => self.free_spot(0., 40.),
        });
        let step = Step::new(self.next_id(), kind, x.round(), y.round());
        let id = step.id;
        self.try_edit(|f| {
            f.steps.push(step);
            if let Some((from, exit)) = from {
                f.put(from, exit, id);
            }
        })?;
        Ok(id)
    }

    /// Onde o botão "adicionar" liga a etapa nova: a escolhida ou a última com saída livre.
    pub fn free_exit(&self, preferred: Option<StepId>) -> Option<(StepId, Exit)> {
        let free = |s: &Step| {
            s.exits()
                .iter()
                .find(|e| **e != Exit::No && s.targets(**e).is_empty())
                .map(|e| (s.id, *e))
        };
        if let Some(found) = preferred.and_then(|id| self.step(id)).and_then(free) {
            return Some(found);
        }
        let reached = self.analyze().lanes;
        self.steps
            .iter()
            .filter(|s| reached.contains_key(&s.id))
            .filter(|s| free(s).is_some())
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .and_then(free)
    }

    /// Põe uma etapa no meio de uma ligação e empurra as seguintes.
    pub fn insert(
        &mut self,
        kind: Kind,
        from: StepId,
        exit: Exit,
        to: StepId,
    ) -> Result<StepId, String> {
        let (Some(a), Some(b)) = (self.step(from), self.step(to)) else {
            return Err("Essa ligação não existe mais.".into());
        };
        let id = self.next_id();
        let forward = b.x > a.x;
        let limit = b.x;
        let (x, y) = if forward {
            (a.x + WIDTH + GAP, b.y)
        } else {
            self.free_spot((a.x + b.x) / 2., a.y.max(b.y) + 230.)
        };
        self.try_edit(|f| {
            let push = x + WIDTH + GAP - limit;
            if forward && push > 0. {
                for s in f.steps.iter_mut().filter(|s| s.id != from && s.x >= limit) {
                    s.x += push;
                }
            }
            let mut step = Step::new(id, kind, x.round(), y.round());
            step.links.insert(step.exits()[0], vec![to]);
            f.steps.push(step);
            if let Some(list) = f.step_mut(from).and_then(|s| s.links.get_mut(&exit)) {
                for t in list.iter_mut().filter(|t| **t == to) {
                    *t = id;
                }
            }
        })?;
        Ok(id)
    }

    /// Remove a etapa e religa quem chegava nela ao que vinha depois.
    pub fn remove(&mut self, id: StepId) -> bool {
        let Some(step) = self.step(id).filter(|s| s.kind != Kind::Start).cloned() else {
            return false;
        };
        let after = step.targets(step.exits()[0]).to_vec();
        let cut = |f: &mut Flow, after: &[StepId]| {
            f.steps.retain(|s| s.id != id);
            for s in &mut f.steps {
                let own = s.id;
                for (exit, list) in &mut s.links {
                    if let Some(at) = list.iter().position(|t| *t == id) {
                        let rest = if *exit == Exit::No { &[][..] } else { after };
                        list.splice(at..=at, rest.iter().copied());
                        let mut seen = BTreeSet::new();
                        list.retain(|t| *t != own && *t != id && seen.insert(*t));
                    }
                }
            }
        };
        if self.try_edit(|f| cut(f, &after)).is_err() {
            cut(self, &[]);
        }
        true
    }

    /// Fecha com uma etapa Juntar os caminhos que ficaram abertos na divisão de `step`.
    pub fn close_split(&mut self, step: StepId) -> Result<StepId, String> {
        let analysis = self.analyze();
        let lane = analysis.lanes.get(&step).cloned().unwrap_or_default();
        let prefix = split_prefix(&lane).to_string();
        if prefix.is_empty() {
            return Err("Essa etapa não está num caminho paralelo.".into());
        }
        let inside: Vec<StepId> = analysis
            .lanes
            .iter()
            .filter(|(_, l)| l.starts_with(&prefix) && !l[prefix.len()..].contains('/'))
            .map(|(id, _)| *id)
            .collect();
        // Se um dos caminhos já chega a um Juntar, os outros vão para o mesmo.
        let existing = inside.iter().filter_map(|id| self.step(*id)).find_map(|s| {
            s.live_links().flat_map(|(_, t)| t).copied().find(|t| {
                self.step(*t).is_some_and(|t| t.kind == Kind::Join)
                    && analysis.lanes.get(t).is_some_and(|l| l == parent_lane(&lane))
            })
        });
        let right = inside.iter().filter_map(|id| self.step(*id)).map(|s| s.x).fold(0., f32::max);
        let top = self.step(step).map_or(40., |s| s.y);
        let (x, y) = self.free_spot(right + WIDTH + GAP, top);
        let new = self.next_id();
        let id = existing.unwrap_or(new);
        self.try_edit(|f| {
            if existing.is_none() {
                f.steps.push(Step::new(new, Kind::Join, x, y));
            }
            for from in &inside {
                let Some(s) = f.step_mut(*from) else { continue };
                for exit in s.exits().iter().filter(|e| **e != Exit::No) {
                    let list = s.links.entry(*exit).or_default();
                    if list.is_empty() {
                        list.push(id);
                    }
                }
            }
        })?;
        Ok(id)
    }
}

// ---- medidas ---- fixas, para o quadro saber onde está cada saída.

pub const HEAD: f32 = 52.;
pub const TEXT: f32 = 44.;
pub const SKILLS: f32 = 26.;
pub const CONVERSATION: f32 = 26.;
pub const EXIT: f32 = 30.;

/// O texto mostrado no cartão; em Juntar ele explica o conflito.
pub fn shows_text(step: &Step) -> bool {
    step.kind == Kind::Join || !step.text.trim().is_empty()
}

pub fn height(step: &Step) -> f32 {
    exit_y(step, 0) - EXIT / 2. + EXIT * step.exits().len() as f32 + 4.
}

/// Centro da saída, medido do topo da etapa.
pub fn exit_y(step: &Step, index: usize) -> f32 {
    let mut y = HEAD;
    if step.kind == Kind::Agent {
        y += CONVERSATION;
    }
    if shows_text(step) {
        y += TEXT;
    }
    if !step.skills.is_empty() {
        y += SKILLS;
    }
    y + EXIT * (index as f32 + 0.5)
}

// ---- exemplos ----

pub fn examples() -> Vec<Flow> {
    let col = |n: f32| n * (WIDTH + GAP);
    let step = |id, kind, name: &str, x, y, links: &[(Exit, &[StepId])], text: &str| Step {
        name: name.into(),
        text: text.into(),
        links: links.iter().map(|(e, t)| (*e, t.to_vec())).collect(),
        ..Step::new(id, kind, x, y)
    };
    use {Exit::*, Kind::*};
    let pr = |id, x, y| Step {
        writes: false,
        ..step(id, Agent, "Subir PR", x, y, &[], "Envie a branch e abra o pull request.")
    };
    vec![
        Flow {
            name: "Fazer, revisar e subir PR".into(),
            steps: vec![
                step(1, Start, "Tarefa", 0., 40., &[(Next, &[2])], ""),
                step(
                    2,
                    Agent,
                    "Fazer",
                    col(1.),
                    40.,
                    &[(Next, &[3])],
                    "Implemente a tarefa e faça commits pequenos.",
                ),
                Step {
                    review: true,
                    writes: false,
                    ..step(
                        3,
                        Agent,
                        "Revisar",
                        col(2.),
                        40.,
                        &[(Ok, &[4]), (No, &[2])],
                        "Compare o resultado com o pedido. Liste só problemas reais.",
                    )
                },
                pr(4, col(3.), 40.),
            ],
            agents: false,
            attempts: None,
            minutes: None,
        },
        Flow {
            name: "Corrigir bug com testes".into(),
            steps: vec![
                step(1, Start, "Tarefa", 0., 40., &[(Next, &[2])], ""),
                step(
                    2,
                    Agent,
                    "Achar e corrigir",
                    col(1.),
                    40.,
                    &[(Next, &[3])],
                    "Reproduza o defeito antes de mudar o código.",
                ),
                step(3, Command, "Testes", col(2.), 40., &[(Ok, &[4]), (No, &[2])], "npm test"),
                step(
                    4,
                    Human,
                    "Conferir a correção",
                    col(3.),
                    40.,
                    &[(Ok, &[5]), (No, &[2])],
                    "Abra o app e veja se o defeito sumiu.",
                ),
                pr(5, col(4.), 40.),
            ],
            agents: false,
            attempts: None,
            minutes: None,
        },
        Flow {
            name: "Dividir e juntar".into(),
            steps: vec![
                step(1, Start, "Tarefa", 0., 130., &[(Next, &[2, 3])], ""),
                step(
                    2,
                    Agent,
                    "Fazer a API",
                    col(1.),
                    0.,
                    &[(Next, &[4])],
                    "Faça só a parte do servidor.",
                ),
                step(
                    3,
                    Agent,
                    "Fazer a tela",
                    col(1.),
                    250.,
                    &[(Next, &[4])],
                    "Faça só a parte da interface.",
                ),
                step(4, Join, "Juntar", col(2.), 130., &[(Next, &[5])], ""),
                step(5, Command, "Testes", col(3.), 130., &[(Ok, &[6]), (No, &[7])], "npm test"),
                pr(6, col(4.), 20.),
                step(
                    7,
                    Agent,
                    "Corrigir",
                    col(4.),
                    250.,
                    &[(Next, &[5])],
                    "Corrija o que os testes apontaram.",
                ),
            ],
            agents: false,
            attempts: None,
            minutes: None,
        },
    ]
}

/// Um agente e um teste, repetidos até o teste passar ou as tentativas acabarem. O comando
/// nasce vazio: quem usa escolhe o que prova que a tarefa está pronta.
pub fn ralph() -> Flow {
    let col = |n: f32| n * (WIDTH + GAP);
    let step = |id, kind, x, links: &[(Exit, StepId)]| Step {
        links: links.iter().map(|(e, t)| (*e, vec![*t])).collect(),
        ..Step::new(id, kind, x, 40.)
    };
    Flow {
        name: "Ralph".into(),
        steps: vec![
            step(1, Kind::Start, 0., &[(Exit::Next, 2)]),
            Step {
                name: "Fazer".into(),
                text: "Implemente a tarefa e faça commits pequenos. Um teste roda depois do seu \
                       aviso e é ele que decide se acabou."
                    .into(),
                ..step(2, Kind::Agent, col(1.), &[(Exit::Next, 3)])
            },
            Step {
                name: "Teste".into(),
                text: String::new(),
                ..step(3, Kind::Command, col(2.), &[(Exit::No, 2)])
            },
        ],
        agents: false,
        attempts: Some(3),
        minutes: Some(DEFAULT_MINUTES),
    }
}

/// O Ralph da abertura rápida: o modelo, com o agente, o teste e os limites escolhidos.
pub fn ralph_with(harness: &str, command: &str, attempts: u32, minutes: u32) -> Flow {
    let mut flow = ralph();
    for step in &mut flow.steps {
        match step.kind {
            Kind::Agent => step.harness = harness.into(),
            Kind::Command => step.text = command.into(),
            _ => {}
        }
    }
    flow.attempts = Some(attempts);
    flow.minutes = Some(minutes);
    flow
}

/// Os que o agente pode executar numa tarefa do quadro. Nenhum sobe PR: quem pediu junta.
pub fn agent_flows() -> Vec<Flow> {
    use {Exit::*, Kind::*};
    let line = |name: &str, steps: Vec<Step>| {
        let mut all = vec![Step::new(1, Start, 0., 40.)];
        all.extend(steps);
        let last = all.len();
        // Em fila; quem confere devolve para a etapa que faz.
        let maker = all.iter().rev().find(|s| s.kind == Agent && s.writes).map_or(2, |s| s.id);
        for (i, step) in all.iter_mut().enumerate() {
            step.x = i as f32 * (WIDTH + GAP);
            let next = (i + 1 < last).then_some(i as StepId + 2);
            let exit = if step.review { Ok } else { Next };
            step.links = next.map(|n| (exit, vec![n])).into_iter().collect();
            if step.review {
                step.links.insert(No, vec![maker]);
            }
        }
        Flow { name: name.into(), steps: all, agents: true, ..Default::default() }
    };
    let step = |id, name: &str, text: &str| Step {
        name: name.into(),
        text: text.into(),
        ..Step::new(id, Agent, 0., 40.)
    };
    let test = |id| Step {
        review: true,
        writes: false,
        ..step(
            id,
            "Testar",
            "Rode os testes do projeto e exercite cada critério da tarefa como a pessoa usaria. \
             Aprove só com prova: diga o que rodou e o resultado.",
        )
    };
    let review = |id| Step {
        review: true,
        writes: false,
        ..step(
            id,
            "Revisar",
            "Compare as mudanças com o pedido e com cada critério. Peça ajustes só por problema \
             real, com o comando que falha ou a linha que contraria o critério.",
        )
    };
    vec![
        line(
            "Simples",
            vec![step(2, "Fazer", "Implemente a tarefa e faça commits pequenos."), test(3)],
        ),
        line(
            "Bug",
            vec![
                step(
                    2,
                    "Reproduzir",
                    "Ache a causa e escreva um teste que falha por este defeito. Não corrija \
                     ainda. No resumo, diga a causa e o comando que falha.",
                ),
                step(3, "Corrigir", "Corrija a causa. O teste da etapa anterior tem de passar."),
                test(4),
                review(5),
            ],
        ),
        line(
            "Completo",
            vec![
                Step {
                    writes: false,
                    ..step(
                        2,
                        "Planejar",
                        "Leia o código e divida o trabalho em fatias que possam ser conferidas \
                         sozinhas. Escreva o plano no resumo.",
                    )
                },
                step(3, "Fazer", "Siga o plano, uma fatia por vez, com um commit em cada."),
                test(4),
                review(5),
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parallel() -> Flow {
        examples().remove(2)
    }

    #[test]
    fn examples_are_ready_to_run() {
        for f in examples().into_iter().chain(agent_flows()) {
            assert_eq!(f.analyze().problems, vec![], "{}", f.name);
        }
    }

    #[test]
    fn lanes_open_at_the_split_and_close_at_the_join() {
        let lanes = parallel().analyze().lanes;
        assert_eq!((lanes[&2].as_str(), lanes[&3].as_str()), ("/1.n.1", "/1.n.2"));
        assert!([1, 4, 5, 6, 7].iter().all(|id| lanes[id].is_empty()));
        assert_eq!(lane_label("/1.n.2/3.o.1"), "caminho 2.1");
    }

    #[test]
    fn a_lane_that_never_joins_blocks_the_flow() {
        let mut f = parallel();
        f.unlink(3, Exit::Next, 4);
        assert_eq!(f.blocker(), Some(Problem::Open(3)));
        assert_eq!(f.close_split(3), Ok(4), "usa o Juntar que já existe");
        assert_eq!(f.blocker(), None);

        f.remove(4);
        assert!(matches!(f.blocker(), Some(Problem::Open(..))), "sem Juntar, não roda");
    }

    #[test]
    fn closing_a_split_creates_the_join() {
        let mut f = Flow::empty("x");
        let a = f.add(Kind::Agent, Some((1, Exit::Next)), None).unwrap();
        let b = f.add(Kind::Agent, Some((1, Exit::Next)), None).unwrap();
        assert!(matches!(f.blocker(), Some(Problem::Open(..))));
        let j = f.close_split(a).unwrap();
        assert_eq!(f.step(b).unwrap().targets(Exit::Next), [j]);
        assert_eq!(f.blocker(), None);
    }

    #[test]
    fn links_cannot_mix_lanes() {
        let mut f = parallel();
        assert!(f.link(2, Exit::Next, 3).is_err(), "de um caminho para o outro");
        let before = f.clone();
        f.step_mut(2).unwrap().review = true;
        f.step_mut(2).unwrap().links.insert(Exit::Ok, vec![4]);
        assert!(f.link(2, Exit::No, 1).is_err(), "ninguém volta para a tarefa");
        assert_ne!(f, before);
        assert!(f.link(5, Exit::No, 5).is_err());
    }

    #[test]
    fn siblings_must_reach_the_same_join() {
        let mut f = Flow::empty("x");
        let a = f.add(Kind::Agent, Some((1, Exit::Next)), None).unwrap();
        let b = f.add(Kind::Agent, Some((1, Exit::Next)), None).unwrap();
        f.add(Kind::Join, Some((a, Exit::Next)), None).unwrap();
        assert!(f.add(Kind::Join, Some((b, Exit::Next)), None).is_err());
    }

    #[test]
    fn a_loop_without_a_return_never_ends() {
        let mut f = Flow::empty("x");
        let a = f.add(Kind::Agent, Some((1, Exit::Next)), None).unwrap();
        let b = f.add(Kind::Agent, Some((a, Exit::Next)), None).unwrap();
        assert_eq!(f.link(b, Exit::Next, a), Ok(()));
        assert!(matches!(f.blocker(), Some(Problem::Endless(_))));
    }

    #[test]
    fn insert_and_remove_keep_the_chain() {
        let mut f = examples().remove(0);
        let id = f.insert(Kind::Command, 2, Exit::Next, 3).unwrap();
        assert_eq!(f.step(2).unwrap().targets(Exit::Next), [id]);
        assert_eq!(f.step(id).unwrap().targets(Exit::Ok), [3]);
        assert!(f.step(3).unwrap().x >= f.step(id).unwrap().x + WIDTH);
        assert!(f.remove(id));
        assert_eq!(f.step(2).unwrap().targets(Exit::Next), [3]);
        assert!(!f.remove(1), "a tarefa não sai");
        // Quem devolvia para a etapa removida fica sem devolução.
        f.remove(2);
        assert!(f.step(3).unwrap().targets(Exit::No).is_empty());
        assert_eq!(f.step(1).unwrap().targets(Exit::Next), [3]);
    }

    #[test]
    fn survives_json() {
        for f in examples() {
            let text = serde_json::to_string(&f).unwrap();
            assert_eq!(serde_json::from_str::<Flow>(&text).unwrap(), f);
        }
    }

    #[test]
    fn conversations_survive_json_and_old_steps_start_separately() {
        let mut f = agent_flows().remove(1);
        f.step_mut(3).unwrap().conversation_from = Some(2);
        f.step_mut(4).unwrap().conversation_from = Some(3);
        assert_eq!(f.blocker(), None);
        assert_eq!(f.conversation_root(4), 2);
        assert_eq!(f.conversation_root(5), 5, "a revisão continua independente");
        let mut value = serde_json::to_value(&f).unwrap();
        assert_eq!(serde_json::from_value::<Flow>(value.clone()).unwrap(), f);
        for s in value["steps"].as_array_mut().unwrap() {
            s.as_object_mut().unwrap().remove("conversation_from");
        }
        let old: Flow = serde_json::from_value(value).unwrap();
        assert!(old.steps.iter().all(|s| s.conversation_from.is_none()));
    }

    #[test]
    fn conversations_require_matching_agents_models_and_existing_sources() {
        let mut f = agent_flows().remove(1);
        f.step_mut(3).unwrap().conversation_from = Some(2);
        f.step_mut(2).unwrap().model = "outro".into();
        assert_eq!(f.blocker(), Some(Problem::Conversation(3)));
        f.step_mut(2).unwrap().model.clear();
        f.step_mut(2).unwrap().harness = "codex".into();
        assert_eq!(f.blocker(), Some(Problem::Conversation(3)));
        f.step_mut(2).unwrap().harness = "claude".into();
        assert_eq!(f.blocker(), None);
        f.step_mut(3).unwrap().conversation_from = Some(4);
        assert_eq!(f.blocker(), Some(Problem::Conversation(3)), "não vem do futuro");
        f.step_mut(3).unwrap().conversation_from = Some(3);
        assert_eq!(f.blocker(), Some(Problem::Conversation(3)), "não pode apontar para si");
        f.step_mut(3).unwrap().conversation_from = Some(2);
        f.remove(2);
        assert_eq!(f.blocker(), Some(Problem::Conversation(3)), "não perde a escolha em silêncio");
    }

    #[test]
    fn conversations_cross_commands_but_not_parallel_boundaries() {
        let mut f = agent_flows().remove(1);
        f.step_mut(3).unwrap().kind = Kind::Command;
        f.step_mut(3).unwrap().text = "cargo test".into();
        f.step_mut(3).unwrap().links = [(Exit::Ok, vec![4])].into();
        assert!(f.conversation_sources(4).contains(&2));
        f.step_mut(4).unwrap().conversation_from = Some(2);
        assert_eq!(f.blocker(), None);

        let mut split = Flow::empty("Paralelo");
        let a = split.add(Kind::Agent, Some((1, Exit::Next)), None).unwrap();
        let b = split.add(Kind::Agent, Some((a, Exit::Next)), None).unwrap();
        let c = split.add(Kind::Agent, Some((a, Exit::Next)), None).unwrap();
        let join = split.close_split(b).unwrap();
        let after = split.add(Kind::Agent, Some((join, Exit::Next)), None).unwrap();
        assert!(split.conversation_sources(b).is_empty());
        assert!(split.conversation_sources(c).is_empty());
        assert!(split.conversation_sources(after).is_empty());
        split.step_mut(c).unwrap().conversation_from = Some(b);
        assert!(split.analyze().problems.contains(&Problem::Conversation(c)));
    }

    #[test]
    fn checks_of_agent_flows_send_back_to_who_writes() {
        let bug = agent_flows().remove(1);
        assert_eq!(bug.step(5).unwrap().targets(Exit::No), [3]);
        assert_eq!(bug.step(4).unwrap().targets(Exit::Ok), [5]);
        assert!(examples().iter().all(|f| !f.agents), "os que sobem PR não são do agente");
    }

    fn tested(attempts: u32) -> Flow {
        let mut f = ralph();
        f.attempts = Some(attempts);
        f.step_mut(3).unwrap().text = "cargo test".into();
        f
    }

    #[test]
    fn a_ralph_only_starts_with_a_test_and_a_request() {
        assert_eq!(ralph().analyze().problems, vec![Problem::NoText(3)], "a pessoa escolhe");
        let mut blank = ralph();
        blank.step_mut(3).unwrap().text = " \n ".into();
        assert_eq!(blank.blocker(), Some(Problem::NoText(3)));
        assert!(blank.refuses("frete").unwrap().contains("Falta o comando"));

        assert_eq!(tested(3).refuses("frete"), None);
        assert!(tested(3).refuses(" \n").unwrap().contains("Escreva a tarefa"));
    }

    #[test]
    fn a_ralph_needs_at_least_one_attempt() {
        for ok in [1, 3, MAX_ATTEMPTS] {
            assert_eq!(tested(ok).analyze().problems, vec![], "{ok}");
        }
        for bad in [0, MAX_ATTEMPTS + 1] {
            assert_eq!(tested(bad).blocker(), Some(Problem::Attempts), "{bad}");
        }
    }

    #[test]
    fn the_deadline_of_a_ralph_is_positive() {
        for ok in [Some(1), Some(60), Some(MAX_MINUTES), None] {
            assert_eq!(Flow { minutes: ok, ..tested(3) }.refuses("frete"), None, "{ok:?}");
        }
        for bad in [0, MAX_MINUTES + 1] {
            let f = Flow { minutes: Some(bad), ..tested(3) };
            assert_eq!(f.blocker(), Some(Problem::Minutes), "{bad}");
            assert!(f.refuses("frete").unwrap().contains("prazo"));
        }
        let old: Flow = serde_json::from_str(r#"{"name":"x","steps":[],"attempts":3}"#).unwrap();
        assert_eq!(old.minutes, None);
    }

    #[test]
    fn an_agent_with_its_own_loop_cannot_be_in_a_ralph() {
        let agent = |own_loop| {
            move |id: &str| Harness {
                id: id.into(),
                name: "Meu CLI".into(),
                own_loop,
                ..Default::default()
            }
        };
        assert!(tested(3).rival_loop(agent(true)).unwrap().contains("Meu CLI"));
        assert_eq!(tested(3).rival_loop(agent(false)), None);
        for f in examples().into_iter().chain(agent_flows()) {
            assert_eq!(f.rival_loop(agent(true)), None, "{}", f.name);
        }
    }

    #[test]
    fn the_editor_never_leaves_the_accepted_deadlines() {
        let less = [60, 7, 5, 1].map(|n| step_minutes(Some(n), false));
        assert_eq!(less, [55, 5, 1, 1]);
        let more = [1, 7, 60, MAX_MINUTES].map(|n| step_minutes(Some(n), true));
        assert_eq!(more, [5, 10, 65, MAX_MINUTES]);
        assert_eq!(step_minutes(None, false), 60);
    }

    #[test]
    fn a_ralph_is_one_agent_and_one_test() {
        let broken: [fn(&mut Flow); 6] = [
            |f| assert!(f.add(Kind::Human, Some((3, Exit::Ok)), None).is_ok()),
            |f| assert!(f.add(Kind::Agent, None, None).is_ok()),
            |f| f.unlink(3, Exit::No, 2),
            |f| f.step_mut(2).unwrap().writes = false,
            |f| f.step_mut(2).unwrap().review = true,
            |f| assert!(f.remove(2)),
        ];
        for (i, change) in broken.iter().enumerate() {
            let mut f = tested(3);
            change(&mut f);
            assert!(f.analyze().problems.contains(&Problem::Shape), "{i}");
            assert!(f.refuses("frete").is_some(), "{i}");
        }
    }

    #[test]
    fn the_limit_of_attempts_survives_json_and_old_flows_have_none() {
        let text = serde_json::to_string(&tested(1)).unwrap();
        assert_eq!(serde_json::from_str::<Flow>(&text).unwrap(), tested(1));

        let old: Flow = serde_json::from_str(r#"{"name":"x","steps":[]}"#).unwrap();
        assert_eq!(old.attempts, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("attempts"));
    }
}
