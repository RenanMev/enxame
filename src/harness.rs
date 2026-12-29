//! Quais agentes existem e como cada um é iniciado. O Enxame só executa o CLI
//! oficial que a pessoa instalou; login e assinatura ficam com ele.

mod capabilities;
pub mod observe;
pub mod version;

pub use capabilities::{Capability, Support};

use std::{
    io::Read as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

use anyhow::Result;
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
    /// Chaves de API que fariam o CLI cobrar por uso em vez da assinatura.
    pub api_env: Vec<String>,
    pub subscription_only: bool,
    /// A pessoa diz que este agente já repete sozinho até a tarefa ficar pronta (um Ralph
    /// dentro do próprio CLI). Dois controladores na mesma tarefa não têm limite certo.
    pub own_loop: bool,
    /// Observação consentida, ligada ao programa e à versão conferidos.
    pub observe: Option<observe::Checked>,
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
            api_env: vec![],
            subscription_only: true,
            own_loop: false,
            observe: None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Start<'a> {
    New { prompt: &'a str, model: Option<&'a str> },
    Resume { model: Option<&'a str> },
}

impl Harness {
    pub fn arguments(&self, start: Start) -> Vec<String> {
        let mut out = Vec::new();
        match start {
            Start::Resume { model } => {
                let resumes = !self.resume_args.is_empty();
                let first = if resumes { &self.resume_args } else { &self.start_args };
                out.extend(first.iter().cloned());
                self.push_args(model, &mut out);
            }
            Start::New { prompt, model } => {
                out.extend(self.start_args.iter().cloned());
                self.push_args(model, &mut out);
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

    /// Os argumentos fixos, com o modelo da tarefa no lugar do deles.
    fn push_args(&self, model: Option<&str>, out: &mut Vec<String>) {
        match model.filter(|_| self.takes_model()) {
            Some(model) => {
                out.extend(["--model".into(), model.into()]);
                out.extend(without_model(&self.args));
            }
            None => out.extend(self.args.iter().cloned()),
        }
    }

    /// Sugestões, da mais nova para a mais antiga. Vazio: a pessoa digita.
    pub fn models(&self) -> Vec<String> {
        match self.id.as_str() {
            // Apelidos: sempre apontam para a versão mais nova.
            "claude" => strings(&["fable", "opus", "sonnet", "haiku"]),
            "codex" => {
                let home = std::env::var_os("CODEX_HOME").map(PathBuf::from);
                home.or_else(|| Some(dirs::home_dir()?.join(".codex")))
                    .and_then(|d| std::fs::read_to_string(d.join("models_cache.json")).ok())
                    .map(|text| codex_models(&text))
                    .unwrap_or_default()
            }
            _ => vec![],
        }
    }

    /// Libera só o comando de aviso, para o agente não parar pedindo permissão. O resto
    /// segue as regras da pessoa. Com `=`: separado, o Claude leria o pedido como regra.
    pub fn allowing(mut self, command: &Path) -> Self {
        if self.id == "claude" && self.is_official() {
            self.args.push(format!(
                "--allowedTools=Bash({} *)",
                crate::text::shell_quote(&command.to_string_lossy())
            ));
        }
        self
    }

    pub fn unset_env(&self) -> Vec<String> {
        let mut out: Vec<String> = ["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT"]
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
            api_env: strings(&["OPENAI_API_KEY", "CODEX_API_KEY"]),
            ..Default::default()
        },
        Harness {
            id: "cursor".into(),
            name: "Cursor".into(),
            command: "cursor-agent".into(),
            resume_args: strings(&["--continue"]),
            api_env: strings(&["CURSOR_API_KEY"]),
            ..Default::default()
        },
        Harness {
            id: "kiro".into(),
            name: "Kiro".into(),
            command: "kiro-cli".into(),
            start_args: strings(&["chat"]),
            resume_args: strings(&["chat", "--resume"]),
            api_env: strings(&["KIRO_API_KEY"]),
            ..Default::default()
        },
        Harness {
            id: "gemini".into(),
            name: "Gemini".into(),
            command: "gemini".into(),
            resume_args: strings(&["--resume", "latest"]),
            prompt: PromptStyle::Flag("--prompt-interactive".into()),
            api_env: strings(&["GEMINI_API_KEY", "GOOGLE_API_KEY"]),
            ..Default::default()
        },
        Harness {
            id: "copilot".into(),
            name: "Copilot".into(),
            command: "copilot".into(),
            resume_args: strings(&["--continue"]),
            prompt: PromptStyle::Flag("--interactive".into()),
            ..Default::default()
        },
        Harness {
            id: "opencode".into(),
            name: "OpenCode".into(),
            command: "opencode".into(),
            resume_args: strings(&["--continue"]),
            prompt: PromptStyle::Flag("--prompt".into()),
            api_env: strings(&["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GEMINI_API_KEY"]),
            ..Default::default()
        },
    ]
}

/// De onde vem a configuração de um agente.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Factory,
    /// De fábrica, com estes campos mudados pela pessoa.
    Changed(Vec<&'static str>),
    Yours,
}

impl Harness {
    pub fn origin(&self) -> Origin {
        let Some(base) = builtin().into_iter().find(|b| b.id == self.id) else {
            return Origin::Yours;
        };
        let changed: Vec<_> = [
            ("nome", self.name != base.name),
            ("comando", self.command != base.command),
            ("argumentos", self.args != base.args),
            ("início", self.start_args != base.start_args),
            ("retomada", self.resume_args != base.resume_args),
            ("pedido", self.prompt != base.prompt),
            ("chaves de API", self.api_env != base.api_env),
            ("só assinatura", self.subscription_only != base.subscription_only),
            ("observação", self.observe != base.observe),
        ]
        .into_iter()
        .filter_map(|(field, differs)| differs.then_some(field))
        .collect();
        if changed.is_empty() {
            Origin::Factory
        } else {
            Origin::Changed(changed)
        }
    }
}

/// Um campo que falta num agente de fábrica vem da fábrica; um presente, até vazio, é da
/// pessoa. Sem isso, um JSON escrito à mão perderia a proteção da assinatura.
fn parse(text: &str) -> serde_json::Result<Vec<Harness>> {
    let saved: Vec<serde_json::Map<String, serde_json::Value>> = serde_json::from_str(text)?;
    let base = builtin();
    saved
        .into_iter()
        .map(|entry| {
            let id = entry.get("id").and_then(|id| id.as_str());
            let mut whole = match base.iter().find(|b| Some(b.id.as_str()) == id) {
                Some(b) => serde_json::to_value(b)?,
                None => serde_json::json!({}),
            };
            whole.as_object_mut().expect("um agente é um objeto").extend(entry);
            serde_json::from_value(whole)
        })
        .collect()
}

/// Os de fábrica, com as mudanças da pessoa por cima, e depois os criados por ela.
pub fn load(file: &Path) -> Result<Vec<Harness>> {
    let saved: Vec<Harness> = match std::fs::read_to_string(file) {
        Ok(text) => parse(&text).map_err(|e| {
            // A próxima mudança grava por cima; o original fica ao lado.
            std::fs::copy(file, file.with_extension("json.invalido")).ok();
            anyhow::anyhow!("{} não é um JSON válido ({e}); guardei uma cópia", file.display())
        })?,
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

/// A lista que o próprio Codex guarda, sem os modelos que ele esconde.
fn codex_models(cache: &str) -> Vec<String> {
    let Ok(cache) = serde_json::from_str::<serde_json::Value>(cache) else { return vec![] };
    let models = cache["models"].as_array().into_iter().flatten();
    models
        .filter(|m| m["visibility"] == "list")
        .filter_map(|m| m["slug"].as_str().map(String::from))
        .take(5)
        .collect()
}

/// Tira o modelo fixado nos argumentos: alguns CLIs recusam a opção repetida.
fn without_model(args: &[String]) -> Vec<String> {
    let mut out = vec![];
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--model" || arg == "-m" {
            args.next();
        } else if !arg.starts_with("--model=") {
            out.push(arg.clone());
        }
    }
    out
}

/// O terminal puro: o shell da pessoa, sem agente nenhum.
pub const TERMINAL: &str = "_terminal";

/// Fica fora de `builtin` porque não é um agente a configurar.
pub fn terminal() -> Harness {
    Harness { id: TERMINAL.into(), name: "Terminal".into(), command: shell(), ..Default::default() }
}

/// Uma tarefa que roda um fluxo inteiro, com um terminal por etapa.
pub const FLOW: &str = "_fluxo";

pub fn flow() -> Harness {
    Harness { id: FLOW.into(), name: "Fluxo".into(), ..Default::default() }
}

pub fn shell() -> String {
    std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or("/bin/bash".into())
}

/// Argumentos e variáveis de ambiente.
pub type ShellSetup = (Vec<String>, Vec<(String, String)>);

/// O que faz o bash mostrar a pasta do projeto no prompt em
/// vez do worktree. Outros shells ficam como estão.
pub fn short_prompt(shell: &str, data: &Path, dir: &Path, project: &Path) -> Option<ShellSetup> {
    const RC: &str = include_str!("bashrc.sh");
    if dir == project || Path::new(shell).file_name()? != "bash" {
        return None;
    }
    let file = data.join("bashrc.sh");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(RC) {
        std::fs::write(&file, RC).ok()?;
    }
    Some((
        vec!["--rcfile".into(), file.to_str()?.into()],
        vec![
            ("ENXAME_DIR".into(), dir.to_str()?.into()),
            ("ENXAME_PROJECT".into(), project.to_str()?.into()),
        ],
    ))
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

/// O agente que uma linha de comando está rodando. Os feitos em Node aparecem como
/// `node /pasta/agente`.
pub fn running<'a>(args: &[String], known: &'a [Harness]) -> Option<&'a Harness> {
    fn name(arg: &str) -> &str {
        let last = arg.rsplit('/').next().unwrap_or(arg);
        last.split_whitespace().next().unwrap_or("")
    }
    let find = |arg: &String| known.iter().find(|h| name(arg) == name(&h.command));
    let program = args.first().filter(|a| !name(a).is_empty())?;
    let script = || {
        ["node", "bun", "deno", "python3", "bash", "sh"]
            .contains(&name(program))
            .then(|| args[1..].iter().find(|a| !a.starts_with('-')))?
    };
    find(program).or_else(|| find(script()?))
}

pub fn find_program(command: &str, path: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    let runnable =
        |p: &Path| p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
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

/// O inverso de `expand_home`, para mostrar caminhos na tela.
pub fn shorten_home(path: &Path) -> String {
    match dirs::home_dir().and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_opened_by_hand_are_recognized() {
        let known = builtin();
        let run = |line: &str| {
            let args: Vec<String> = line.split('|').map(Into::into).collect();
            running(&args, &known).map(|h| h.id.clone())
        };
        assert_eq!(run("claude").as_deref(), Some("claude"));
        assert_eq!(run("/usr/bin/codex|resume|--last").as_deref(), Some("codex"));
        assert_eq!(run("node|--no-warnings|/opt/bin/gemini").as_deref(), Some("gemini"));
        assert_eq!(run("vim|claude"), None);
        assert_eq!(run("bash"), None);
        assert_eq!(run(""), None);
    }

    #[test]
    fn bash_prompt_shows_the_project() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let (tree, project) = (home.join("dados/copia 1"), home.join("Docs/loja"));
        for d in [tree.join("src"), home.join("dados/copia 10")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(home.join(".bashrc"), "PS1='eu:\\w[$?]'").unwrap();
        assert!(short_prompt("/bin/zsh", &home, &tree, &project).is_none());
        assert!(short_prompt("/bin/bash", &home, &tree, &tree).is_none());
        let (args, env) = short_prompt("/bin/bash", &home, &tree, &project).unwrap();
        let prompt = |cwd: &Path| {
            let out = Command::new("/bin/bash")
                .args(&args)
                .args(["-ic", "(exit 3); echo \"${PS1@P}\""])
                .envs(env.clone())
                .env("HOME", &home)
                .current_dir(cwd)
                .stdin(Stdio::null())
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        assert_eq!(prompt(&tree), "eu:~/Docs/loja[3]");
        assert_eq!(prompt(&tree.join("src")), "eu:~/Docs/loja/src[3]");
        assert_eq!(prompt(&home.join("dados/copia 10")), "eu:~/dados/copia 10[3]");
        assert_eq!(prompt(&home), "eu:~[3]");
        assert_eq!(prompt(Path::new("/")), "eu:/[3]");
    }

    #[test]
    fn home_is_shortened() {
        for shown in ["~", "~/Documentos/enxame", "/opt/loja"] {
            assert_eq!(shorten_home(&expand_home(shown)), shown);
        }
        let sibling = format!("{}2/x", dirs::home_dir().unwrap().display());
        assert_eq!(shorten_home(Path::new(&sibling)), sibling);
    }

    fn get(id: &str) -> Harness {
        builtin().into_iter().find(|h| h.id == id).unwrap()
    }

    #[test]
    fn command_lines() {
        let new = |p| Start::New { prompt: p, model: None };
        assert_eq!(get("claude").arguments(new("oi")), ["oi"]);
        assert_eq!(get("claude").arguments(new("  ")), [""; 0]);
        assert_eq!(get("claude").arguments(new("--help")), [" --help"]);
        assert_eq!(get("kiro").arguments(new("oi")), ["chat", "oi"]);
        assert_eq!(get("gemini").arguments(new("oi")), ["--prompt-interactive", "oi"]);
        let mut codex = get("codex");
        codex.args = strings(&["-m", "x"]);
        let resume = |model| codex.arguments(Start::Resume { model });
        assert_eq!(resume(None), ["resume", "--last", "-m", "x"]);
        assert_eq!(resume(Some("y")), ["resume", "--last", "--model", "y"]);
    }

    #[test]
    fn chosen_model_replaces_the_fixed_one() {
        let with = |model| Start::New { prompt: "oi", model: Some(model) };
        assert_eq!(get("claude").arguments(with("opus")), ["--model", "opus", "oi"]);
        assert_eq!(get("kiro").arguments(with("x")), ["chat", "--model", "x", "oi"]);
        let mut codex = get("codex");
        codex.args = strings(&["-m", "velho", "--search", "--model=outro"]);
        assert_eq!(codex.arguments(with("novo")), ["--model", "novo", "--search", "oi"]);
        // Nem o shell nem um agente próprio recebem uma opção que podem não conhecer.
        assert_eq!(terminal().arguments(Start::New { prompt: "", model: Some("x") }), [""; 0]);
    }

    #[test]
    fn only_the_notice_is_allowed() {
        let start = || Start::New { prompt: "oi", model: None };
        let claude = get("claude").allowing(Path::new("/w/.enxame/avisar-2"));
        assert_eq!(claude.arguments(start()), ["--allowedTools=Bash(/w/.enxame/avisar-2 *)", "oi"]);
        assert_eq!(get("codex").allowing(Path::new("/w/a")).arguments(start()), ["oi"]);
    }

    #[test]
    fn reads_the_codex_list() {
        let cache =
            r#"{"models":[{"slug":"a","visibility":"list"},{"slug":"b","visibility":"hide"}]}"#;
        assert_eq!(codex_models(cache), ["a"]);
        assert!(codex_models("quebrado").is_empty());
    }

    #[test]
    fn api_keys_only_leak_when_allowed() {
        let mut h = get("claude");
        assert!(h.unset_env().contains(&"ANTHROPIC_API_KEY".into()));
        h.subscription_only = false;
        assert!(!h.unset_env().contains(&"ANTHROPIC_API_KEY".into()));
    }

    #[test]
    fn a_native_loop_is_declared_and_saved() {
        assert!(builtin().iter().all(|h| !h.own_loop), "ninguém adivinha");
        let old: Harness = serde_json::from_str(r#"{"id":"claude","command":"claude"}"#).unwrap();
        assert!(!old.own_loop);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("h.json");
        let mut all = load(&file).unwrap();
        all[0].own_loop = true;
        save(&file, &all).unwrap();
        assert!(load(&file).unwrap()[0].own_loop);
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

    fn load_text(text: &str) -> Result<Vec<Harness>> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("h.json");
        std::fs::write(&file, text).unwrap();
        load(&file)
    }

    #[test]
    fn missing_fields_come_from_the_factory() {
        let all = load_text(
            r#"[{"id":"claude","args":["x"]},
                {"id":"kiro","resume_args":[],"api_env":[]},
                {"id":"meu","command":"m"}]"#,
        )
        .unwrap();
        assert_eq!(all[0], Harness { args: strings(&["x"]), ..get("claude") });
        assert!(all[0].unset_env().contains(&"ANTHROPIC_API_KEY".into()));
        let kiro = all.iter().find(|h| h.id == "kiro").unwrap();
        // Vazio de propósito continua vazio.
        assert_eq!((kiro.resume_args.len(), kiro.api_env.len()), (0, 0));
        assert_eq!(kiro.start_args, ["chat"]);
        let mine = Harness { id: "meu".into(), command: "m".into(), ..Default::default() };
        assert_eq!(all.last(), Some(&mine));
        assert!(load_text(r#"[{"id":"claude","args":3}]"#).is_err());
        assert!(load_text("{").is_err());
    }

    #[test]
    fn editing_keeps_arguments_and_protection() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("h.json");
        let mut all = builtin();
        // Um arquivo completo, como as versões anteriores gravavam.
        all[0].args = split_args(r#"--append-system-prompt "diga \"oi\"" 'a b'"#);
        all[1].args = strings(&["--search"]);
        all[1].subscription_only = false;
        save(&file, &all).unwrap();
        let again = load(&file).unwrap();
        assert_eq!(again, all);
        assert_eq!(again[0].args, ["--append-system-prompt", "diga \"oi\"", "a b"]);
        assert!(again[0].unset_env().contains(&"ANTHROPIC_API_KEY".into()));
        assert!(!again[1].unset_env().contains(&"OPENAI_API_KEY".into()));
    }

    #[test]
    fn factory_and_changes_are_told_apart() {
        assert!(builtin().iter().all(|h| h.origin() == Origin::Factory));
        let mut h = get("codex");
        h.args = strings(&["--search"]);
        h.subscription_only = false;
        assert_eq!(h.origin(), Origin::Changed(vec!["argumentos", "só assinatura"]));
        assert_eq!(Harness { id: "meu".into(), ..h }.origin(), Origin::Yours);
    }

    #[test]
    fn finds_programs() {
        assert!(find_program("sh", "/nada:/bin").is_some());
        assert!(find_program("nao-existe-xyz", "/bin").is_none());
        assert!(login_path().contains("/bin"));
    }
}
