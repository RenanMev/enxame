//! A versão instalada de um agente. Executa o programa dele, então só a pedido da pessoa.

use std::{
    process::Command,
    time::{Duration, Instant},
};

use super::{find_program, Harness};
use crate::process;

pub const TIMEOUT: Duration = Duration::from_secs(5);
/// Quem escreve mais que isto não respondeu à pergunta.
const MAX_ANSWER: usize = 4096;
const MAX_LINE: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Version {
    Found(String),
    Missing,
    Slow,
    /// Recusou a opção, falhou ou respondeu algo que não parece uma versão.
    Unclear,
}

impl Harness {
    /// Os sete de fábrica documentam `--version`. Um comando trocado ou próprio poderia
    /// entender outra coisa, então nem é perguntado.
    pub fn tells_version(&self) -> bool {
        self.is_official()
    }
}

/// Bloqueia até `timeout`; chame fora da thread da interface. Roda só `--version`, sem as
/// chaves de API e fora de qualquer projeto. Nenhum arquivo de login é lido aqui.
pub fn probe(h: &Harness, path: &str, timeout: Duration) -> Version {
    if !h.tells_version() {
        return Version::Unclear;
    }
    let Some(program) = find_program(&h.command, path) else { return Version::Missing };
    let mut cmd = Command::new(program);
    cmd.arg("--version").env("PATH", path).current_dir("/");
    // Todas as chaves, mesmo com “Só assinatura” desligado: aqui elas não servem para nada.
    for name in h.unset_env().iter().chain(&h.api_env) {
        cmd.env_remove(name);
    }
    let started = Instant::now();
    match process::run(cmd, timeout) {
        Ok(out) if out.ok => read(&out.stdout).map_or(Version::Unclear, Version::Found),
        Err(_) if started.elapsed() >= timeout => Version::Slow,
        _ => Version::Unclear,
    }
}

/// A primeira linha escrita, se for curta e tiver algo como `1.2`. As seguintes costumam
/// ser avisos de atualização.
fn read(answer: &str) -> Option<String> {
    if answer.len() > MAX_ANSWER {
        return None;
    }
    let plain = without_escapes(answer);
    let line = plain.lines().map(str::trim).find(|l| !l.is_empty())?;
    let numbered = line
        .as_bytes()
        .windows(3)
        .any(|w| w[0].is_ascii_digit() && w[1] == b'.' && w[2].is_ascii_digit());
    (numbered && line.chars().count() <= MAX_LINE).then(|| line.to_string())
}

/// Tira cores e outros controles; só as quebras de linha ficam.
fn without_escapes(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                // CSI: até a letra final.
                Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                // OSC: até BEL ou ESC \.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\n' => out.push('\n'),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::super::builtin;
    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    /// Uma pasta de programas falsos. Só ela e as do sistema entram no PATH, e nenhum
    /// agente de verdade é procurado.
    struct Bin(tempfile::TempDir);

    impl Bin {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn log(&self) -> PathBuf {
            self.0.path().join("registro")
        }

        /// Anota argumentos, pasta e ambiente, e depois roda `body`.
        fn fake(&self, name: &str, body: &str) -> &Self {
            let file = self.0.path().join(name);
            let log = self.log();
            let log = log.display();
            let script = format!(
                "#!/bin/sh\n{{ echo \"args=$#:$*\"; echo \"cwd=$(pwd)\"; env; }} >> '{log}'\n{body}\n"
            );
            // Quem escreve é outro processo: um `fork` de outro teste herdaria o arquivo ainda
            // aberto aqui, e o sistema se recusaria a executá-lo.
            let write = "printf %s \"$1\" > \"$0\" && chmod 755 \"$0\"";
            let done = Command::new("sh").args(["-c", write]).arg(&file).arg(script).status();
            assert!(done.unwrap().success());
            self
        }

        fn ask(&self, h: &Harness, timeout: Duration) -> Version {
            probe(h, &format!("{}:/usr/bin:/bin", self.0.path().display()), timeout)
        }
    }

    fn get(id: &str) -> Harness {
        builtin().into_iter().find(|h| h.id == id).unwrap()
    }

    #[test]
    fn asks_only_the_version_and_hides_the_keys() {
        for h in builtin() {
            let bin = Bin::new();
            bin.fake(&h.command, "echo 'agente 1.2.3'; echo 'há uma 1.2.4'");
            // Mesmo com a proteção desligada, a pergunta não leva chave nenhuma.
            let h = Harness { subscription_only: false, ..h };
            assert_eq!(bin.ask(&h, LONG), Version::Found("agente 1.2.3".into()), "{}", h.id);
            let log = std::fs::read_to_string(bin.log()).unwrap();
            assert_eq!(log.matches("args=").count(), 1);
            assert!(log.starts_with("args=1:--version\ncwd=/\n"), "{log}");
            for key in &h.api_env {
                assert!(!log.contains(&format!("\n{key}=")), "{key}");
            }
        }
    }

    #[test]
    fn keys_of_the_environment_are_removed() {
        // `env_remove` é o que protege; o ambiente dos testes não é mexido.
        let bin = Bin::new();
        bin.fake("codex", "echo 1.0");
        let h = Harness { api_env: vec!["HOME".into()], subscription_only: false, ..get("codex") };
        assert_eq!(bin.ask(&h, LONG), Version::Found("1.0".into()));
        assert!(!std::fs::read_to_string(bin.log()).unwrap().contains("\nHOME="));
    }

    #[test]
    fn failures_are_told_apart() {
        let bin = Bin::new();
        assert_eq!(bin.ask(&get("kiro"), LONG), Version::Missing);

        bin.fake("claude", "exec sleep 60");
        let started = Instant::now();
        assert_eq!(bin.ask(&get("claude"), Duration::from_millis(200)), Version::Slow);
        assert!(started.elapsed() < Duration::from_secs(5));

        bin.fake("codex", "echo '9.9.9'; echo 'unknown option --version' >&2; exit 2");
        assert_eq!(bin.ask(&get("codex"), LONG), Version::Unclear);
        bin.fake("gemini", "head -c 3000000 /dev/zero | tr '\\0' 1");
        assert_eq!(bin.ask(&get("gemini"), LONG), Version::Unclear);
        bin.fake("copilot", "echo 'sem número'");
        assert_eq!(bin.ask(&get("copilot"), LONG), Version::Unclear);
    }

    #[test]
    fn other_commands_never_run() {
        let bin = Bin::new();
        bin.fake("outro", "echo 1.0").fake("claude", "echo 1.0");
        let swapped = Harness { command: "outro".into(), ..get("claude") };
        let custom = Harness { id: "proprio-1".into(), ..get("claude") };
        for h in [swapped, custom, super::super::terminal()] {
            assert!(!h.tells_version());
            assert_eq!(bin.ask(&h, LONG), Version::Unclear);
        }
        assert!(!Path::new(&bin.log()).exists());
    }

    #[test]
    fn answers_are_cleaned() {
        let ok = |text: &str, line: &str| assert_eq!(read(text).as_deref(), Some(line));
        ok("\n\x1b[1;32m2.1.0\x1b[0m (Claude Code)\r\n", "2.1.0 (Claude Code)");
        ok("\x1b]0;título 9.9\x07codex-cli 0.9\n", "codex-cli 0.9");
        ok("\x1b]0;t\x1b\\1.5\n", "1.5");
        assert_eq!(read(""), None);
        assert_eq!(read("erro 3"), None);
        assert_eq!(read(&"1.0 ".repeat(30)), None);
    }
}
