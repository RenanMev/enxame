//! Quais agentes existem e como cada um é iniciado. O Enxame só executa o CLI
//! oficial que a pessoa instalou; login e assinatura ficam com ele.

use std::{
    io::Read as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptStyle {
    /// `agente "faça isto"`
    #[default]
    Positional,
    /// `agente -i "faça isto"`
    Flag(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Harness {
    pub id: String,
    pub name: String,
    pub command: String,
    /// Sempre presentes, inclusive ao retomar.
    pub args: Vec<String>,
    /// Subcomando que abre uma conversa nova, se o CLI exigir um.
    pub start_args: Vec<String>,
    /// O que retoma a última conversa da pasta. Vazio: não sabe retomar.
    pub resume_args: Vec<String>,
    pub prompt: PromptStyle,
    pub color: u32,
    /// Chaves de API que fariam o CLI cobrar por uso em vez da assinatura.
    pub api_env: Vec<String>,
    pub subscription_only: bool,
}

impl Default for Harness {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            command: String::new(),
            args: vec![],
            start_args: vec![],
            resume_args: vec![],
            prompt: PromptStyle::Positional,
            color: 0xa8a598,
            api_env: vec![],
            subscription_only: true,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Start<'a> {
    New { prompt: &'a str },
    Resume,
}

impl Harness {
    pub fn arguments(&self, start: Start) -> Vec<String> {
        let mut out = Vec::new();
        match start {
            Start::Resume if !self.resume_args.is_empty() => {
                out.extend(self.resume_args.iter().cloned());
                out.extend(self.args.iter().cloned());
            }
            Start::Resume => {
                out.extend(self.start_args.iter().cloned());
                out.extend(self.args.iter().cloned());
            }
            Start::New { prompt } => {
                out.extend(self.start_args.iter().cloned());
                out.extend(self.args.iter().cloned());
                let prompt = prompt.trim();
                if !prompt.is_empty() {
                    if let PromptStyle::Flag(flag) = &self.prompt {
                        out.push(flag.clone());
                    }
                    // Um pedido que comece com "-" não pode virar opção do CLI.
                    out.push(match prompt.starts_with('-') {
                        true => format!(" {prompt}"),
                        false => prompt.to_string(),
                    });
                }
            }
        }
        out
    }

    pub fn unset_env(&self) -> Vec<String> {
        let mut out: Vec<String> =
            ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT"]
                .map(String::from)
                .to_vec();
        if self.subscription_only {
            out.extend(self.api_env.iter().cloned());
        }
        out
    }

    pub fn glyph(&self) -> String {
        // Vários nomes começam com C; duas letras bastam para distinguir.
        if self.id == "codex" {
            return "Cx".into();
        }
        let mut chars = self.name.chars();
        let first = chars.next().unwrap_or('?').to_uppercase();
        first.chain(chars.next()).collect()
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

pub fn builtin() -> Vec<Harness> {
    vec![
        Harness {
            id: "claude".into(),
            name: "Claude Code".into(),
            command: "claude".into(),
            resume_args: strings(&["--continue"]),
            color: 0xd97757,
            api_env: strings(&[
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
            ]),
            ..Default::default()
        },
        Harness {
            id: "codex".into(),
            name: "Codex".into(),
            command: "codex".into(),
            resume_args: strings(&["resume", "--last"]),
            color: 0x9fb8d8,
            api_env: strings(&["OPENAI_API_KEY", "CODEX_API_KEY"]),
            ..Default::default()
        },
        Harness {
            id: "cursor".into(),
            name: "Cursor".into(),
            command: "cursor-agent".into(),
            resume_args: strings(&["resume"]),
            color: 0xd8d5cc,
            api_env: strings(&["CURSOR_API_KEY"]),
            ..Default::default()
        },
        Harness {
            id: "kiro".into(),
            name: "Kiro".into(),
            command: "kiro-cli".into(),
            start_args: strings(&["chat"]),
            resume_args: strings(&["chat", "--resume"]),
            color: 0xb08cf0,
            api_env: strings(&["KIRO_API_KEY"]),
            ..Default::default()
        },
        Harness {
            id: "gemini".into(),
            name: "Gemini".into(),
            command: "gemini".into(),
            resume_args: strings(&["--resume", "latest"]),
            prompt: PromptStyle::Flag("--prompt-interactive".into()),
            color: 0x6fa8ea,
            api_env: strings(&["GEMINI_API_KEY", "GOOGLE_API_KEY"]),
            ..Default::default()
        },
        Harness {
            id: "copilot".into(),
            name: "Copilot".into(),
            command: "copilot".into(),
            resume_args: strings(&["--continue"]),
            prompt: PromptStyle::Flag("--interactive".into()),
            color: 0x86c98f,
            ..Default::default()
        },
        Harness {
            id: "opencode".into(),
            name: "OpenCode".into(),
            command: "opencode".into(),
            resume_args: strings(&["--continue"]),
            prompt: PromptStyle::Flag("--prompt".into()),
            color: 0xe0a3b8,
            api_env: strings(&["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GEMINI_API_KEY"]),
            ..Default::default()
        },
    ]
}

/// Os de fábrica, com as mudanças da pessoa por cima, e depois os criados por ela.
pub fn load(file: &Path) -> Result<Vec<Harness>> {
    let saved: Vec<Harness> = match std::fs::read_to_string(file) {
        Ok(text) => serde_json::from_str(&text)
            .with_context(|| format!("{} não é um JSON válido", file.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(e.into()),
    };
    let mut all = builtin();
    for h in saved {
        match all.iter_mut().find(|b| b.id == h.id) {
            Some(slot) => *slot = h,
            None => all.push(h),
        }
    }
    Ok(all)
}

pub fn save(file: &Path, all: &[Harness]) -> Result<()> {
    let base = builtin();
    let changed: Vec<&Harness> = all.iter().filter(|h| !base.contains(h)).collect();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&changed)?)?;
    std::fs::rename(&tmp, file)?;
    Ok(())
}

/// Divide argumentos como um shell faria: espaços separam, aspas agrupam.
pub fn split_args(text: &str) -> Vec<String> {
    let (mut out, mut cur, mut open, mut quote) = (vec![], String::new(), false, None);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                open = true;
            }
            (Some('"') | None, '\\') => {
                cur.extend(chars.next());
                open = true;
            }
            (None, c) if c.is_whitespace() => {
                if open {
                    out.push(std::mem::take(&mut cur));
                }
                open = false;
            }
            (_, c) => {
                cur.push(c);
                open = true;
            }
        }
    }
    if open {
        out.push(cur);
    }
    out
}

pub fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.is_empty() || a.contains(|c: char| c.is_whitespace() || "\"'\\".contains(c)) {
                format!("\"{}\"", a.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// PATH do shell de login. Aberto pelo menu do sistema, o app herdaria um PATH
/// sem `~/.local/bin`, nvm e afins, e não acharia os agentes.
pub fn login_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        let own = std::env::var("PATH").unwrap_or_default();
        let from_shell = query_shell_path().unwrap_or_default();
        let mut parts: Vec<&str> = Vec::new();
        for p in from_shell.split(':').chain(own.split(':')) {
            if !p.is_empty() && !parts.contains(&p) {
                parts.push(p);
            }
        }
        parts.join(":")
    })
}

pub fn shell() -> String {
    std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or("/bin/bash".into())
}

fn query_shell_path() -> Option<String> {
    const MARK: &str = "__ENXAME_PATH__";
    use std::os::unix::process::CommandExt as _;
    let mut cmd = Command::new(shell());
    cmd.args(["-ilc", &format!("printf '{MARK}%s{MARK}' \"$(printenv PATH)\"")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Sessão própria: um shell interativo não pode mexer no terminal de quem
    // abriu o app.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut all, mut buf) = (Vec::new(), [0u8; 4096]);
        while let Ok(n @ 1..) = stdout.read(&mut buf) {
            all.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&all);
            if let Some(path) = text.split(MARK).nth(1).filter(|_| text.matches(MARK).count() > 1) {
                tx.send(path.to_string()).ok();
                break;
            }
        }
    });
    let result = rx.recv_timeout(Duration::from_secs(4)).ok();
    let deadline = Instant::now() + Duration::from_millis(300);
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > deadline {
            child.kill().ok();
            child.wait().ok();
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    result
}

pub fn find_program(command: &str, path: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    let runnable = |p: &Path| {
        p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if command.contains('/') {
        let p = expand_home(command);
        return runnable(&p).then_some(p);
    }
    path.split(':').map(|d| Path::new(d).join(command)).find(|p| runnable(p))
}

pub fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix('~'), dirs::home_dir()) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(id: &str) -> Harness {
        builtin().into_iter().find(|h| h.id == id).unwrap()
    }

    #[test]
    fn command_lines() {
        let new = |p| Start::New { prompt: p };
        assert_eq!(get("claude").arguments(new("oi")), ["oi"]);
        assert_eq!(get("claude").arguments(new("  ")), [""; 0]);
        assert_eq!(get("claude").arguments(new("--help")), [" --help"]);
        assert_eq!(get("kiro").arguments(new("oi")), ["chat", "oi"]);
        assert_eq!(get("gemini").arguments(new("oi")), ["--prompt-interactive", "oi"]);
        let mut codex = get("codex");
        codex.args = strings(&["-m", "x"]);
        assert_eq!(codex.arguments(Start::Resume), ["resume", "--last", "-m", "x"]);
    }

    #[test]
    fn api_keys_only_leak_when_allowed() {
        let mut h = get("claude");
        assert!(h.unset_env().contains(&"ANTHROPIC_API_KEY".into()));
        h.subscription_only = false;
        assert!(!h.unset_env().contains(&"ANTHROPIC_API_KEY".into()));
    }

    #[test]
    fn args_round_trip() {
        let args = strings(&["--model", "a b", "", "x\"y", "c\\d"]);
        assert_eq!(split_args(&join_args(&args)), args);
        assert_eq!(split_args("  --a 'b c'  "), ["--a", "b c"]);
    }

    #[test]
    fn only_changes_are_saved() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("h.json");
        let mut all = load(&file).unwrap();
        assert_eq!(all, builtin());
        all[1].args = strings(&["--search"]);
        all.push(Harness { id: "meu".into(), name: "Meu".into(), ..Default::default() });
        save(&file, &all).unwrap();
        assert_eq!(load(&file).unwrap(), all);
        assert!(!std::fs::read_to_string(&file).unwrap().contains("claude"));
    }

    #[test]
    fn finds_programs() {
        assert!(find_program("sh", "/nada:/bin").is_some());
        assert!(find_program("nao-existe-xyz", "/bin").is_none());
        assert!(login_path().contains("/bin"));
    }
}
