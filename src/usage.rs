//! Quanto da assinatura já foi usado. Quem responde é o próprio programa do agente, já
//! logado: nenhuma credencial é lida aqui e nenhum pedido chega ao modelo.
//! Tudo bloqueia; chame fora da thread da interface.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::process::CommandExt as _,
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::{bail, Context as _, Result};
use serde_json::{json, Value};

use crate::harness::{self, Harness};

const TIMEOUT: Duration = Duration::from_secs(25);

/// Mês, dia, hora e minuto no fuso da pessoa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reset {
    pub date: Option<(u32, u32)>,
    pub hour: u32,
    pub minute: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limit {
    pub name: String,
    pub used: u32,
    pub reset: Option<Reset>,
}

const SESSION: &str = "Sessão";
const WEEK: &str = "Semana";

impl Limit {
    /// A hora para o que volta hoje ou é a sessão; o dia para o resto.
    pub fn returns(&self, today: (u32, u32)) -> Option<String> {
        let r = self.reset?;
        Some(match r.date {
            Some((month, day)) if self.name != SESSION && (month, day) != today => {
                format!("{day:02}/{month:02}")
            }
            _ => format!("{:02}:{:02}", r.hour, r.minute),
        })
    }
}

/// O limite que acaba primeiro é o que importa num relance.
pub fn tightest(limits: &[Limit]) -> Option<&Limit> {
    limits.iter().rev().max_by_key(|l| l.used)
}

/// Só os programas oficiais: um comando trocado pela pessoa não saberia responder.
pub fn supports(h: &Harness) -> bool {
    let name = Path::new(&h.command).file_name().and_then(|n| n.to_str());
    matches!(h.id.as_str(), "claude" | "codex") && name == Some(h.id.as_str())
}

pub fn read(h: &Harness, path: &str) -> Result<Vec<Limit>> {
    let program = harness::find_program(&h.command, path).context("não está instalado")?;
    let mut cmd = Command::new(program);
    cmd.env("PATH", path);
    for name in h.unset_env() {
        cmd.env_remove(name);
    }
    // A pasta do Enxame: não é um projeto, então nada de configuração alheia entra.
    if let Some(dir) = dirs::data_dir().map(|d| d.join("enxame")).filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    let limits = if h.id == "claude" {
        // Sem hooks, MCP nem histórico: é só uma pergunta.
        cmd.args(["-p", "/usage", "--output-format", "text", "--strict-mcp-config"]);
        cmd.args(["--no-session-persistence", "--settings", r#"{"disableAllHooks":true}"#]);
        let mut text = String::new();
        talk(cmd, &[], |line| {
            text.push_str(line);
            text.push('\n');
            None::<()>
        })?;
        parse_claude(&text)
    } else {
        cmd.arg("app-server");
        let client =
            json!({"name": "enxame", "title": "Enxame", "version": env!("CARGO_PKG_VERSION")});
        let ask = [
            json!({"id": 0, "method": "initialize", "params": {"clientInfo": client}}),
            json!({"method": "initialized"}),
            json!({"id": 1, "method": "account/rateLimits/read"}),
        ];
        let answer = talk(cmd, &ask, |line| {
            serde_json::from_str::<Value>(line).ok().filter(|m| m["id"] == 1)
        })?;
        parse_codex(&answer.context("o Codex não respondeu")?)
    };
    if limits.is_empty() {
        bail!("sem limites para mostrar");
    }
    Ok(limits)
}

/// Escreve as perguntas e lê linha a linha até `done` responder, o programa sair ou o
/// tempo acabar. O programa nunca fica para trás.
fn talk<T>(
    mut cmd: Command,
    ask: &[Value],
    mut done: impl FnMut(&str) -> Option<T>,
) -> Result<Option<T>> {
    let mut child = cmd
        .stdin(if ask.is_empty() { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    let out = child.stdout.take().context("sem saída")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    // Aberta até o fim: fechar a entrada encerraria o servidor antes da resposta.
    let mut input = child.stdin.take();
    if let Some(input) = &mut input {
        for message in ask {
            let _ = writeln!(input, "{message}");
        }
    }
    let end = Instant::now() + TIMEOUT;
    let result = loop {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(line) => {
                if let Some(found) = done(&line) {
                    break Ok(Some(found));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break Ok(None),
            Err(mpsc::RecvTimeoutError::Timeout) => break Err(anyhow::anyhow!("demorou demais")),
        }
    };
    // SAFETY: o filho é líder do próprio grupo e ainda não foi recolhido.
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    let _ = child.wait();
    result
}

/// `Current week (all models): 32% used · day 4 of 7 · resets Dec 30, 12am (America/Sao_Paulo)`
fn parse_claude(text: &str) -> Vec<Limit> {
    text.lines()
        .filter_map(|line| {
            let (title, rest) = line.trim().strip_prefix("Current ")?.split_once(": ")?;
            let used = rest.split_once('%')?.0.trim().parse::<f64>().ok()?;
            let name = match title {
                "session" => SESSION.to_string(),
                "week" | "week (all models)" => WEEK.to_string(),
                other => {
                    // Também é semanal; o modelo é o que o distingue.
                    let model = other.strip_prefix("week (")?.trim_end_matches(')');
                    model.trim_end_matches(" only").to_string()
                }
            };
            let reset = rest.split(" · ").find_map(|p| p.trim().strip_prefix("resets "));
            Some(Limit { name, used: percent(used), reset: reset.and_then(parse_reset) })
        })
        .collect()
}

/// `Dec 26, 8:20pm (America/Sao_Paulo)`, ou só a hora.
fn parse_reset(text: &str) -> Option<Reset> {
    let text = text.split(" (").next()?.trim();
    let (date, clock) = match text.rsplit_once(", ") {
        Some((date, clock)) => (Some(date), clock),
        None => (None, text),
    };
    let date = match date {
        Some(d) => {
            const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
            let mut parts = d.split([' ', ',']);
            let month = MONTHS.find(parts.next()?.get(..3)?)? as u32 / 3 + 1;
            Some((month, parts.next()?.parse().ok()?))
        }
        None => None,
    };
    let clock = clock.trim().to_lowercase();
    let (digits, noon) = match (clock.strip_suffix("am"), clock.strip_suffix("pm")) {
        (Some(d), _) => (d, 0),
        (_, Some(d)) => (d, 12),
        _ => return None,
    };
    let (hour, minute) = digits.trim().split_once(':').unwrap_or((digits.trim(), "0"));
    let hour = hour.parse::<u32>().ok()? % 12 + noon;
    Some(Reset { date, hour, minute: minute.parse().ok()? })
}

fn parse_codex(answer: &Value) -> Vec<Limit> {
    let all = &answer["result"]["rateLimits"];
    ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let limit = &all[key];
            let used = percent(limit["usedPercent"].as_f64()?);
            let name = match limit["windowDurationMins"].as_u64() {
                Some(300) => SESSION.into(),
                Some(10080) => WEEK.into(),
                Some(m) if m >= 1440 => format!("{} dias", m / 1440),
                Some(m) => format!("{} h", m.div_ceil(60)),
                None => "Limite".into(),
            };
            let reset = limit["resetsAt"].as_i64().and_then(local);
            Some(Limit { name, used, reset })
        })
        .collect()
}

fn percent(value: f64) -> u32 {
    value.clamp(0., 100.).round() as u32
}

fn local(epoch: i64) -> Option<Reset> {
    // SAFETY: `tm` é só dados, e `localtime_r` escreve apenas no que recebe.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&(epoch as libc::time_t), &mut tm).is_null() {
            return None;
        }
        tm
    };
    Some(Reset {
        date: Some((tm.tm_mon as u32 + 1, tm.tm_mday as u32)),
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
    })
}

/// Mês e dia de hoje.
pub fn today() -> (u32, u32) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.ok().and_then(|d| local(d.as_secs() as i64)?.date).unwrap_or((0, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_claude_prints() {
        let limits = parse_claude(
            "You are currently using your subscription\n\n\
             Current session: 52% used · 2h 46m of 5h · resets Dec 26, 8:20pm (America/Sao_Paulo)\n\
             Current week (all models): 32% used · day 4 of 7 · resets Dec 30, 12am (America/Sao_Paulo)\n\
             Current week (Sonnet only): 0% used\n\n\
             Last 24h · 709 requests\n  73%  Start fresh",
        );
        let names: Vec<_> = limits.iter().map(|l| (l.name.as_str(), l.used)).collect();
        assert_eq!(names, [("Sessão", 52), ("Semana", 32), ("Sonnet", 0)]);
        let returns: Vec<_> = limits.iter().map(|l| l.returns((12, 26))).collect();
        assert_eq!(returns, [Some("20:20".into()), Some("30/12".into()), None]);
        assert_eq!(limits[1].returns((12, 30)), Some("00:00".into()));
        assert_eq!(tightest(&limits).map(|l| l.used), Some(52));
    }

    #[test]
    fn clock_in_twelve_hours() {
        let at = |t| parse_reset(t).map(|r| (r.date, r.hour, r.minute));
        assert_eq!(at("12pm (UTC)"), Some((None, 12, 0)));
        assert_eq!(at("12:05am"), Some((None, 0, 5)));
        assert_eq!(at("Jan 2, 11:59pm"), Some((Some((1, 2)), 23, 59)));
        assert_eq!(at("em breve"), None);
    }

    #[test]
    fn reads_what_codex_answers() {
        let answer = json!({"id": 1, "result": {"rateLimits": {
            "primary": {"usedPercent": 0, "windowDurationMins": 300, "resetsAt": 1798337211},
            "secondary": {"usedPercent": 12.4, "windowDurationMins": 10080, "resetsAt": null},
        }}});
        let limits = parse_codex(&answer);
        assert_eq!(limits.len(), 2);
        assert_eq!((limits[0].name.as_str(), limits[0].used), ("Sessão", 0));
        assert!(limits[0].reset.is_some());
        assert_eq!(
            (limits[1].name.as_str(), limits[1].used, limits[1].reset),
            ("Semana", 12, None)
        );
        assert!(parse_codex(&json!({"id": 1, "error": {"message": "sem login"}})).is_empty());
    }

    #[test]
    fn only_the_official_programs() {
        let mut all = harness::builtin();
        assert_eq!(all.iter().filter(|h| supports(h)).count(), 2);
        all[0].command = "/tmp/outro.sh".into();
        assert!(!supports(&all[0]));
    }
}
