//! O que cada CLI oferece, segundo a documentação oficial dele. É calculado, nunca gravado:
//! a configuração da pessoa não guarda nada disto.
//!
//! Páginas conferidas em 28/12/2026.

use std::path::Path;

use super::{builtin, Harness, TERMINAL};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// O fabricante descreve o recurso nesta página. Não quer dizer que a versão instalada
    /// foi testada, nem que o Enxame já usa o recurso.
    Verified(&'static str),
    Unknown,
    Absent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capability {
    pub support: Support,
    pub note: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub model: Capability,
    /// Retomar uma conversa escolhida pelo ID, não só a última.
    pub session: Capability,
    pub events: Capability,
    pub usage: Capability,
}

const fn verified(source: &'static str, note: &'static str) -> Capability {
    Capability { support: Support::Verified(source), note }
}

const fn unknown(note: &'static str) -> Capability {
    Capability { support: Support::Unknown, note }
}

const fn all(c: Capability) -> Capabilities {
    Capabilities { model: c, session: c, events: c, usage: c }
}

const CLAUDE: &str = "https://code.claude.com/docs/en/cli-reference";
const CODEX: &str = "https://learn.chatgpt.com/docs/developer-commands?surface=cli";
/// A página saiu do ar quando a documentação do Cursor mudou de endereço.
const CURSOR: &str =
    "https://web.archive.org/web/20260426134642/https://cursor.com/docs/cli/reference/parameters";
const KIRO: &str = "https://kiro.dev/docs/reference/cli-commands/";
const COPILOT: &str =
    "https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference";
const OPENCODE: &str =
    "https://github.com/anomalyco/opencode/blob/dev/packages/cli/src/commands/commands.ts";

const MODEL: &str = "--model";
const READ_HERE: &str = "cota da assinatura, mostrada pelo Enxame";
const ONLY_THERE: &str = "só no próprio CLI, com /usage";

impl Harness {
    /// O programa do fabricante, no PATH ou por caminho absoluto. Com o comando trocado, ou
    /// num agente próprio, nada se sabe sobre as opções que ele aceita.
    pub fn is_official(&self) -> bool {
        let name = Path::new(&self.command).file_name().and_then(|n| n.to_str());
        builtin().iter().any(|b| b.id == self.id && name == Some(b.command.as_str()))
    }

    pub fn capabilities(&self) -> Capabilities {
        if self.id == TERMINAL {
            return all(Capability { support: Support::Absent, note: "é o seu shell" });
        }
        if !self.is_official() {
            return all(unknown("o comando não é o de fábrica"));
        }
        match self.id.as_str() {
            "claude" => Capabilities {
                model: verified(CLAUDE, MODEL),
                session: verified(CLAUDE, "--resume ID"),
                events: verified("https://code.claude.com/docs/en/hooks", "hooks"),
                usage: verified("https://code.claude.com/docs/en/commands", READ_HERE),
            },
            "codex" => Capabilities {
                model: verified(CODEX, MODEL),
                session: verified(CODEX, "resume ID"),
                events: verified("https://learn.chatgpt.com/docs/hooks", "hooks"),
                usage: verified(CODEX, READ_HERE),
            },
            "cursor" => Capabilities {
                model: verified(CURSOR, MODEL),
                session: verified(CURSOR, "--resume ID"),
                events: unknown("há hooks no Cursor, sem confirmação para o cursor-agent"),
                usage: unknown("não achei na documentação"),
            },
            "kiro" => Capabilities {
                model: verified(KIRO, MODEL),
                session: verified(KIRO, "--resume-id ID"),
                events: verified("https://kiro.dev/docs/hooks/", "hooks"),
                usage: verified("https://kiro.dev/docs/reference/slash-commands/", ONLY_THERE),
            },
            "gemini" => Capabilities {
                model: verified("https://geminicli.com/docs/cli/cli-reference/", MODEL),
                session: verified(
                    "https://geminicli.com/docs/cli/session-management/",
                    "--resume ID",
                ),
                events: verified("https://geminicli.com/docs/hooks/", "hooks"),
                usage: verified(
                    "https://geminicli.com/docs/reference/commands/",
                    "só no próprio CLI, com /stats",
                ),
            },
            "copilot" => Capabilities {
                model: verified(COPILOT, MODEL),
                session: verified(COPILOT, "--resume=ID"),
                events: verified(
                    "https://docs.github.com/en/copilot/reference/hooks-reference",
                    "hooks",
                ),
                usage: verified(COPILOT, ONLY_THERE),
            },
            "opencode" => Capabilities {
                // A versão 1 aceita; a 2 só em `run` e `mini`, e recusa opção desconhecida.
                model: unknown("depende da versão: a 2 não aceita --model ao abrir o terminal"),
                session: verified(OPENCODE, "--session ID"),
                events: verified(
                    "https://opencode.ai/docs/build/plugins/server/",
                    "eventos para plugins",
                ),
                usage: verified(OPENCODE, "só no próprio CLI, com opencode stats"),
            },
            _ => all(unknown("ainda não conferido")),
        }
    }

    /// Só recebe `--model` quem comprovadamente aceita.
    pub fn takes_model(&self) -> bool {
        matches!(self.capabilities().model.support, Support::Verified(_))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{terminal, Start};
    use super::*;

    fn get(id: &str) -> Harness {
        builtin().into_iter().find(|h| h.id == id).unwrap()
    }

    /// Modelo, sessão, eventos e uso: `v`erificado, `d`esconhecido ou `a`usente.
    fn states(h: &Harness) -> String {
        let c = h.capabilities();
        let letter = |c: Capability| match c.support {
            Support::Verified(source) => {
                assert!(source.starts_with("https://"), "{source}");
                'v'
            }
            Support::Unknown => 'd',
            Support::Absent => 'a',
        };
        [c.model, c.session, c.events, c.usage].map(letter).iter().collect()
    }

    fn custom() -> Harness {
        Harness { id: "proprio-1".into(), command: "claude".into(), ..Default::default() }
    }

    #[test]
    fn every_agent_has_its_states() {
        let found: Vec<_> = builtin().iter().map(|h| (h.id.clone(), states(h))).collect();
        let expected = [
            ("claude", "vvvv"),
            ("codex", "vvvv"),
            ("cursor", "vvdd"),
            ("kiro", "vvvv"),
            ("gemini", "vvvv"),
            ("copilot", "vvvv"),
            ("opencode", "dvvv"),
        ];
        assert_eq!(found, expected.map(|(id, s)| (id.to_string(), s.to_string())));
        assert_eq!(states(&terminal()), "aaaa");
        // O nome do comando não basta: um agente próprio pode embrulhar o oficial.
        assert_eq!(states(&custom()), "dddd");
    }

    #[test]
    fn unproven_options_are_not_added() {
        let start = || Start::New { prompt: "oi", model: Some("x") };
        let notice = Path::new("/w/avisar");
        let line = |h: Harness| h.allowing(notice).arguments(start());
        let mut claude = get("claude");
        let official = ["--model", "x", "--allowedTools=Bash(/w/avisar *)", "oi"];
        assert_eq!(line(claude.clone()), official);
        claude.command = "/opt/bin/claude".into();
        assert_eq!(line(claude.clone()), official);
        claude.command = "/tmp/outro.sh".into();
        claude.args = vec!["--model".into(), "meu".into()];
        // O que a pessoa escreveu continua valendo; o Enxame é que não acrescenta nada.
        assert_eq!(line(claude.clone()), ["--model", "meu", "oi"]);
        assert_eq!(states(&claude), "dddd");
        assert_eq!(line(get("opencode")), ["--prompt", "oi"]);
        assert_eq!(line(custom()), ["oi"]);
        assert_eq!(line(terminal()), ["oi"]);
    }

    #[test]
    fn usage_agrees_with_who_reads_it() {
        let mut all = builtin();
        all.push(custom());
        all.push(terminal());
        all.push(Harness { command: "/tmp/outro.sh".into(), ..get("codex") });
        for h in all {
            let reads = h.capabilities().usage.note == READ_HERE;
            assert_eq!(reads, crate::usage::supports(&h), "{} {}", h.id, h.command);
        }
    }
}
