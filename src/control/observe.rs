//! Observação optativa do Codex e do Claude Code. O hook do CLI chama este binário, que reduz
//! o JSON recebido a quatro campos. Prompt, resposta, comando e caminhos da conversa não
//! passam daqui. O hook nunca decide nada: não aprova, não nega e não segura o turno.

use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::Result;
use serde::{de::IgnoredAny, Deserialize, Serialize};

use super::{mailbox, FOLDER_ENV};

/// Subcomando interno do binário, chamado pelos hooks.
pub const SUBCOMMAND: &str = "observar";
/// O passe desta aba. Liga o evento ao processo que o Enxame abriu.
pub const INSTANCE_ENV: &str = "ENXAME_INSTANCIA";
/// Turnos encerrados que ainda se reconhecem como velhos.
const OLD_TURNS: usize = 32;

/// Um `tool_input` grande é comum; maior que isto, o evento é descartado.
pub const MAX_INPUT: usize = 1 << 20;
const MAX_ID: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cli {
    Claude,
    Codex,
}

/// Os nomes são os dos dois CLIs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    SessionStart,
    UserPromptSubmit,
    PermissionRequest,
    Stop,
    SubagentStop,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    pub event: Event,
    pub session: String,
    /// `prompt_id` no Claude, `turn_id` no Codex.
    pub turn: Option<String>,
    /// Presente só quando o evento é de um subagente.
    pub agent: Option<String>,
}

/// O resto do JSON é pulado sem ser guardado.
#[derive(Deserialize)]
struct Input {
    hook_event_name: Event,
    session_id: String,
    prompt_id: Option<String>,
    turn_id: Option<String>,
    agent_id: Option<String>,
    /// Trabalho do Claude que continua depois do turno.
    background_tasks: Option<Vec<IgnoredAny>>,
}

/// `None`: nada a avisar, e a heurística do terminal continua valendo.
pub fn translate(cli: Cli, input: &[u8]) -> Option<Signal> {
    if input.len() > MAX_INPUT {
        return None;
    }
    let input: Input = serde_json::from_slice(input).ok()?;
    let turn = match cli {
        Cli::Claude => input.prompt_id,
        Cli::Codex => input.turn_id,
    };
    let mut event = input.hook_event_name;
    // O fim de um subagente nunca é o fim do principal.
    if event == Event::Stop && input.agent_id.is_some() {
        event = Event::SubagentStop;
    }
    let busy = input.background_tasks.is_some_and(|t| !t.is_empty());
    if event == Event::Stop && busy {
        return None;
    }
    let signal = Signal { event, session: input.session_id, turn, agent: input.agent_id };
    signal.is_clean().then_some(signal)
}

impl Signal {
    /// Só identificadores curtos: o que não parece um não é guardado nem repassado.
    pub fn is_clean(&self) -> bool {
        let id = |s: &String| {
            (1..=MAX_ID).contains(&s.len())
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        };
        id(&self.session) && self.turn.iter().chain(&self.agent).all(id)
    }
}

/// O que o hook escreve na saída. O Codex quer um JSON no fim de um turno.
pub fn answer(cli: Cli, event: Event) -> &'static str {
    match (cli, event) {
        (Cli::Codex, Event::Stop | Event::SubagentStop) => "{}",
        _ => "",
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    instance: String,
    signal: Signal,
}

/// Entrega um sinal pela pasta de controle do terminal.
pub fn send(folder: &Path, instance: &str, signal: Signal) -> Result<()> {
    let packet = Packet { instance: instance.into(), signal };
    mailbox::tell(folder, &serde_json::to_vec(&packet)?)
}

/// Os sinais que chegaram, cada um com o passe de quem diz ser.
pub fn receive(dir: &Path, task: i64) -> Vec<(String, Signal)> {
    mailbox::events(dir, task)
        .iter()
        .filter_map(|bytes| serde_json::from_slice::<Packet>(bytes).ok())
        .filter(|p| p.signal.is_clean())
        .map(|p| (p.instance, p.signal))
        .collect()
}

/// O hook em si: lê o JSON do CLI e avisa o app. Qualquer erro só descarta o evento.
fn hook(cli: Cli, mut input: impl Read, folder: Option<PathBuf>, instance: Option<String>) {
    let mut bytes = vec![];
    let read = input.by_ref().take(MAX_INPUT as u64 + 1).read_to_end(&mut bytes);
    // Sem ler o resto, o CLI receberia um erro ao terminar de escrever.
    std::io::copy(&mut input, &mut std::io::sink()).ok();
    let signal = read.ok().and_then(|_| translate(cli, &bytes));
    if let (Some(signal), Some(folder), Some(instance)) = (signal, folder, instance) {
        send(&folder, &instance, signal).ok();
    }
}

/// `enxame observar <cli> <evento>`. Sempre sai com 0: um hook que falha pode segurar o
/// agente. `None`: o pedido não é este.
pub fn run(args: &[String]) -> Option<i32> {
    let [first, rest @ ..] = args else { return None };
    if first != SUBCOMMAND {
        return None;
    }
    let [cli, event] = rest else { return Some(0) };
    let word = |w: &str| serde_json::Value::String(w.into());
    let cli: Option<Cli> = serde_json::from_value(word(cli)).ok();
    let event: Option<Event> = serde_json::from_value(word(event)).ok();
    if let (Some(cli), Some(event)) = (cli, event) {
        let folder = std::env::var_os(FOLDER_ENV).map(PathBuf::from);
        hook(cli, std::io::stdin().lock(), folder, std::env::var(INSTANCE_ENV).ok());
        print!("{}", answer(cli, event));
    }
    Some(0)
}

/// O que um sinal aceito muda no terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Permission,
    TurnEnd,
}

/// O que já se sabe da conversa de uma aba, para recusar o que é velho ou repetido.
#[derive(Debug, Default)]
pub struct Gate {
    session: Option<String>,
    old_sessions: VecDeque<String>,
    turn: Option<String>,
    old: VecDeque<String>,
    ended: bool,
    /// O último pedido de permissão do turno: o agente e quantas vezes a pessoa tinha mexido.
    /// O Claude não dá um número ao pedido.
    asked: HashMap<Option<String>, u64>,
}

impl Gate {
    pub fn accept(&mut self, signal: &Signal, touches: u64) -> Option<Effect> {
        if signal.event == Event::SessionStart {
            if signal.agent.is_none()
                && self.session.as_ref() != Some(&signal.session)
                && !self.old_sessions.contains(&signal.session)
            {
                let mut old_sessions = std::mem::take(&mut self.old_sessions);
                if let Some(previous) = self.session.take() {
                    old_sessions.push_back(previous);
                }
                *self =
                    Self { session: Some(signal.session.clone()), old_sessions, ..Self::default() };
            }
            return None;
        }
        if self.session.as_ref() != Some(&signal.session)
            || signal.event == Event::SubagentStop
            || (signal.event == Event::Stop && signal.agent.is_some())
        {
            return None;
        }
        let turn = signal.turn.as_ref()?;
        if self.old.contains(turn) {
            return None;
        }
        // O turno de um subagente não toma o lugar do turno do principal.
        if signal.agent.is_none() && self.turn.as_ref() != Some(turn) {
            if let Some(before) = self.turn.replace(turn.clone()) {
                self.old.push_back(before);
                if self.old.len() > OLD_TURNS {
                    self.old.pop_front();
                }
            }
            self.ended = false;
            self.asked.clear();
        }
        match signal.event {
            Event::PermissionRequest if !self.ended => {
                (self.asked.insert(signal.agent.clone(), touches) != Some(touches))
                    .then_some(Effect::Permission)
            }
            Event::Stop if !self.ended => {
                self.ended = true;
                Some(Effect::TurnEnd)
            }
            _ => None,
        }
    }
}

/// Uma aba observada. O passe é só dela e não passa a quem herdar o número do terminal.
#[derive(Debug)]
pub struct Instance {
    pub pass: String,
    pub task: i64,
    pub project: i64,
    pub dir: PathBuf,
    /// O id do agente configurado: desligar a opção cala as abas já abertas.
    pub harness: String,
    /// A aba.
    pub view: u64,
    pub gate: Gate,
}

/// Leva cada sinal à aba do passe. O que veio pela pasta de outro terminal, de outro projeto
/// ou de uma aba que não existe mais é descartado.
pub fn route(
    instances: &mut [Instance],
    task: i64,
    dir: &Path,
    found: Vec<(String, Signal)>,
    touches: impl Fn(u64) -> u64,
) -> Vec<(u64, Effect)> {
    found
        .into_iter()
        .filter_map(|(pass, signal)| {
            let to =
                instances.iter_mut().find(|i| i.pass == pass && i.task == task && i.dir == dir)?;
            Some((to.view, to.gate.accept(&signal, touches(to.view))?))
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::{Cli, Event};

    macro_rules! both {
        ($name:literal) => {
            [
                (Cli::Claude, include_str!(concat!("fixtures/claude-", $name, ".json"))),
                (Cli::Codex, include_str!(concat!("fixtures/codex-", $name, ".json"))),
            ]
        };
    }

    pub fn all() -> Vec<(Cli, Event, &'static str)> {
        [
            (Event::SessionStart, both!("session-start")),
            (Event::UserPromptSubmit, both!("user-prompt-submit")),
            (Event::PermissionRequest, both!("permission-request")),
            (Event::Stop, both!("stop")),
            (Event::SubagentStop, both!("subagent-stop")),
        ]
        .into_iter()
        .flat_map(|(event, pair)| pair.map(|(cli, text)| (cli, event, text)))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixtures_are_translated_without_their_content() {
        for (cli, event, text) in fixtures::all() {
            let got =
                translate(cli, text.as_bytes()).unwrap_or_else(|| panic!("{cli:?} {event:?}"));
            assert_eq!(got.event, event, "{cli:?}");
            assert_eq!(got.turn.is_some(), event != Event::SessionStart);
            assert_eq!(got.agent.is_some(), event == Event::SubagentStop);
            let kept = serde_json::to_string(&got).unwrap();
            assert!(!kept.contains("SENTINELA"), "{kept}");
        }
    }

    #[test]
    fn the_answer_never_decides() {
        for (cli, event, _) in fixtures::all() {
            let said = answer(cli, event);
            assert!(said.is_empty() || said == "{}", "{said}");
        }
        assert_eq!(answer(Cli::Codex, Event::Stop), "{}");
        assert_eq!(answer(Cli::Claude, Event::Stop), "");
        assert_eq!(answer(Cli::Codex, Event::PermissionRequest), "");
    }

    #[test]
    fn a_subagent_or_background_work_never_ends_the_turn() {
        for (cli, event, text) in fixtures::all() {
            if event != Event::Stop {
                continue;
            }
            let sub = text.replacen('{', "{\"agent_id\":\"a1\",", 1);
            assert_eq!(translate(cli, sub.as_bytes()).unwrap().event, Event::SubagentStop);
        }
        let stop = include_str!("fixtures/claude-stop.json");
        let busy = stop.replace("\"background_tasks\":[]", "\"background_tasks\":[{\"id\":\"t\"}]");
        assert_ne!(busy, stop);
        assert_eq!(translate(Cli::Claude, busy.as_bytes()), None);
    }

    #[test]
    fn bad_input_is_discarded() {
        let stop = include_str!("fixtures/claude-stop.json");
        for bad in [
            "",
            "não é json",
            "{}",
            "[1]",
            &stop[..stop.len() / 2],
            &stop.replace("\"Stop\"", "\"PreToolUse\""),
            &stop.replace("0b9c1f2a-1111", "../../x"),
            &stop.replace("0b9c1f2a-1111", &"a".repeat(MAX_ID)),
        ] {
            assert_eq!(translate(Cli::Claude, bad.as_bytes()), None, "{bad}");
        }
        let mut big = stop.as_bytes().to_vec();
        big.resize(MAX_INPUT + 1, b' ');
        assert_eq!(translate(Cli::Claude, &big), None);
    }

    /// Um projeto temporário com um terminal de número 1 e uma aba observada.
    fn project(pass: &str, view: u64) -> (tempfile::TempDir, PathBuf, Instance) {
        let dir = tempfile::tempdir().unwrap();
        let folder = mailbox::prepare(dir.path(), 1).unwrap();
        let instance = Instance {
            pass: pass.into(),
            task: 1,
            project: view as i64,
            dir: dir.path().into(),
            harness: "claude".into(),
            view,
            gate: Gate::default(),
        };
        (dir, folder, instance)
    }

    fn signal(event: Event, session: &str, turn: &str) -> Signal {
        let turn = (event != Event::SessionStart).then(|| turn.into());
        Signal { event, session: session.into(), turn, agent: None }
    }

    #[test]
    fn the_hook_reaches_only_its_own_tab() {
        let (a, folder_a, one) = project("passe-a", 10);
        let (b, _, two) = project("passe-b", 20);
        let mut tabs = [one, two];
        let feed = |text: &str, pass: &str| {
            hook(Cli::Claude, text.as_bytes(), Some(folder_a.clone()), Some(pass.into()))
        };
        let start = include_str!("fixtures/claude-session-start.json");
        let permission = include_str!("fixtures/claude-permission-request.json");
        let stop = include_str!("fixtures/claude-stop.json");

        // O passe de um projeto na pasta do outro.
        feed(start, "passe-b");
        feed(permission, "passe-b");
        let got = receive(a.path(), 1);
        assert_eq!(got.len(), 2);
        assert!(route(&mut tabs, 1, a.path(), got, |_| 0).is_empty());
        assert!(receive(b.path(), 1).is_empty());

        feed(start, "passe-a");
        feed(permission, "passe-a");
        feed(permission, "passe-a");
        feed(stop, "passe-a");
        feed(stop, "passe-a");
        for name in std::fs::read_dir(&folder_a).unwrap() {
            let text = std::fs::read_to_string(name.unwrap().path()).unwrap();
            assert!(!text.contains("SENTINELA"), "{text}");
        }
        let got = receive(a.path(), 1);
        assert!(receive(a.path(), 1).is_empty(), "cada evento sai uma vez");
        let effects = route(&mut tabs, 1, a.path(), got, |_| 0);
        assert_eq!(effects, [(10, Effect::Permission), (10, Effect::TurnEnd)]);
    }

    #[test]
    fn old_sessions_old_turns_and_repeats_are_refused() {
        use Event::{PermissionRequest as Ask, SessionStart, Stop, UserPromptSubmit as Prompt};
        let mut gate = Gate::default();
        let mut say = |event, session: &str, turn: &str, touches| {
            gate.accept(&signal(event, session, turn), touches)
        };
        assert_eq!(say(Stop, "s1", "t1", 0), None, "sessão que ninguém abriu");
        say(SessionStart, "s1", "", 0);
        assert_eq!(say(Ask, "s1", "t1", 0), Some(Effect::Permission));
        assert_eq!(say(Ask, "s1", "t1", 0), None);
        assert_eq!(say(Ask, "s1", "t1", 1), Some(Effect::Permission), "a pessoa mexeu");
        assert_eq!(say(Stop, "s1", "t1", 1), Some(Effect::TurnEnd));
        say(SessionStart, "s1", "", 1);
        assert_eq!(say(Stop, "s1", "t1", 1), None, "compactar não reabre o turno");
        say(Prompt, "s1", "t2", 1);
        assert_eq!(say(Stop, "s1", "t1", 1), None, "turno antigo");
        assert_eq!(say(Ask, "s1", "t1", 2), None);
        say(SessionStart, "s2", "", 2);
        assert_eq!(say(Stop, "s1", "t2", 2), None, "sessão antiga");
        say(SessionStart, "s1", "", 2);
        assert_eq!(say(Ask, "s1", "t9", 2), None, "SessionStart antigo não toma a aba");
        assert_eq!(say(Stop, "s2", "t3", 2), Some(Effect::TurnEnd));
        assert_eq!(say(Ask, "s2", "t3", 3), None, "turno encerrado");
    }

    #[test]
    fn a_subagent_neither_ends_the_turn_nor_takes_its_place() {
        let mut gate = Gate::default();
        gate.accept(&signal(Event::SessionStart, "s", ""), 0);
        gate.accept(&signal(Event::UserPromptSubmit, "s", "principal"), 0);
        let of = |event| Signal { agent: Some("sub".into()), ..signal(event, "s", "outro") };
        assert_eq!(gate.accept(&of(Event::SubagentStop), 0), None);
        assert_eq!(gate.accept(&of(Event::Stop), 0), None);
        assert_eq!(gate.accept(&of(Event::PermissionRequest), 0), Some(Effect::Permission));
        let other = Signal { agent: Some("sub2".into()), ..of(Event::PermissionRequest) };
        assert_eq!(gate.accept(&other, 0), Some(Effect::Permission));
        assert_eq!(gate.accept(&of(Event::PermissionRequest), 0), None, "duplicata intercalada");
        let stop = signal(Event::Stop, "s", "principal");
        assert_eq!(gate.accept(&stop, 0), Some(Effect::TurnEnd));
    }

    #[test]
    fn a_broken_or_huge_packet_is_dropped() {
        let (dir, folder, _) = project("p", 1);
        let good =
            r#"{"instance":"p","signal":{"event":"Stop","session":"s","turn":"t","agent":null}}"#;
        let huge = format!("{good}{}", " ".repeat(mailbox::MAX_EVENT as usize));
        for (n, text) in [
            "não é json",
            &huge,
            &good.replace("\"s\"", "\"../s\""),
            &good.replace("}}", ",\"prompt\":\"x\"}}"),
        ]
        .iter()
        .enumerate()
        {
            std::fs::write(folder.join(format!("{n}.evento")), text).unwrap();
        }
        std::os::unix::fs::symlink("/etc/hostname", folder.join("l.evento")).unwrap();
        assert!(receive(dir.path(), 1).is_empty());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "o lixo não se acumula");
        std::fs::write(folder.join("b.evento"), good).unwrap();
        assert_eq!(receive(dir.path(), 1).len(), 1);
        let mut big = std::io::repeat(b'x').take(MAX_INPUT as u64 * 2);
        hook(Cli::Claude, &mut big, Some(folder), Some("p".into()));
        assert_eq!(big.limit(), 0, "a entrada é lida até o fim");
        assert!(receive(dir.path(), 1).is_empty());
    }
}
