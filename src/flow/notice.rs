//! O aviso de fim de etapa. O agente roda um comando que o Enxame deixa no worktree,
//! e o comando grava um arquivo ali mesmo: é o único lugar em que todos os agentes
//! testados conseguem escrever, inclusive dentro do próprio isolamento.

use std::{
    io::Write as _,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

use anyhow::{bail, Context as _, Result};
use serde::{Deserialize, Serialize};

use super::model::StepId;
use crate::{git, text::shell_quote};

/// Subcomando interno do binário, chamado pelo comando que fica no worktree.
pub const SUBCOMMAND: &str = "avisar";
const LIMIT: usize = 8_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// `terminou` ou `aprovado`.
    Ok,
    /// `ajustes`
    No,
    /// `travado`
    Stuck,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub outcome: Outcome,
    pub summary: String,
}

fn folder(dir: &Path) -> PathBuf {
    git::worktrees_of(dir)
}

pub fn command_path(dir: &Path, step: StepId) -> PathBuf {
    folder(dir).join(format!("avisar-{step}"))
}

fn file(dir: &Path, step: StepId, round: u32) -> PathBuf {
    folder(dir).join(format!("aviso-{step}-{round}.json"))
}

/// Deixa o comando pronto. Chamado antes de cada pedido, porque o agente pode ter
/// apagado a pasta com um `git clean`.
pub fn prepare(dir: &Path, step: StepId, round: u32) -> Result<()> {
    let exe = std::env::current_exe()?;
    // Depois de uma atualização com o app aberto, o Linux marca o caminho antigo.
    let exe = exe.to_string_lossy().trim_end_matches(" (deleted)").to_string();
    prepare_with(&exe, dir, step, round)
}

fn prepare_with(exe: &str, dir: &Path, step: StepId, round: u32) -> Result<()> {
    git::own_folder(dir)?;
    std::fs::remove_file(file(dir, step, round)).ok();
    let path = command_path(dir, step);
    let script = format!(
        "#!/bin/sh\nexec {} {SUBCOMMAND} {} {step} \"$@\"\n",
        shell_quote(exe),
        shell_quote(dir.to_str().context("caminho com caracteres inválidos")?)
    );
    // Recria: o projeto pode ter posto ali um link para outro arquivo.
    std::fs::remove_file(&path).ok();
    std::fs::write(&path, script)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

pub fn read(dir: &Path, step: StepId, round: u32) -> Option<Notice> {
    let text = std::fs::read_to_string(file(dir, step, round)).ok()?;
    let mut notice: Notice = serde_json::from_str(&text).ok()?;
    notice.summary = clip(&notice.summary);
    Some(notice)
}

/// Guarda o começo: é onde fica o mais importante.
pub fn clip(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(LIMIT) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.into(),
    }
}

/// O lado do agente: `<pasta> <etapa> <rodada> <resultado> <resumo>`.
pub fn run(args: &[String]) -> Result<String> {
    let [dir, step, rest @ ..] = args else {
        bail!("Este comando é usado pelos agentes de um fluxo.");
    };
    let usage = "Use: <rodada> terminou|aprovado|ajustes|travado 'resumo'";
    let step: StepId = step.parse().context(usage)?;
    let [round, outcome, summary @ ..] = rest else { bail!(usage) };
    let round: u32 = round.parse().context(usage)?;
    let outcome = match outcome.as_str() {
        "terminou" | "aprovado" => Outcome::Ok,
        "ajustes" => Outcome::No,
        "travado" => Outcome::Stuck,
        _ => bail!(usage),
    };
    let summary = clip(&summary.join(" "));
    if summary.is_empty() {
        bail!("Falta o resumo. {usage}");
    }
    let path = file(Path::new(dir), step, round);
    // Escreve ao lado e renomeia: quem lê nunca vê um arquivo pela metade.
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(&serde_json::to_vec(&Notice { outcome, summary })?)?;
    drop(f);
    std::fs::rename(&tmp, &path)?;
    Ok("Aviso recebido. Pare aqui e espere: se houver mais trabalho, ele chega nesta conversa."
        .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(dir: &Path, rest: &[&str]) -> Vec<String> {
        std::iter::once(dir.to_str().unwrap())
            .chain(rest.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn a_notice_goes_from_the_command_to_the_app() {
        let dir = tempfile::tempdir().unwrap();
        prepare(dir.path(), 3, 2).unwrap();
        assert_eq!(read(dir.path(), 3, 2), None);
        run(&args(dir.path(), &["3", "2", "ajustes", "falta", "o teste"])).unwrap();
        let got = read(dir.path(), 3, 2).unwrap();
        assert_eq!((got.outcome, got.summary.as_str()), (Outcome::No, "falta o teste"));
        assert_eq!(read(dir.path(), 3, 3), None, "não vale para outra rodada");
        prepare(dir.path(), 3, 2).unwrap();
        assert_eq!(read(dir.path(), 3, 2), None, "um aviso velho não conta de novo");
    }

    #[test]
    fn bad_calls_explain_themselves() {
        let dir = tempfile::tempdir().unwrap();
        prepare(dir.path(), 1, 1).unwrap();
        for bad in [&["1"][..], &["1", "1"], &["1", "x", "terminou", "a"], &["1", "1", "oi", "a"]] {
            assert!(run(&args(dir.path(), bad)).unwrap_err().to_string().contains("Use:"));
        }
        assert!(run(&args(dir.path(), &["1", "1", "terminou", " "])).is_err());
    }

    #[test]
    fn the_script_survives_odd_folders() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("o'pasta com espaço");
        std::fs::create_dir(&dir).unwrap();
        // `echo` no lugar do app mostra os argumentos como chegariam.
        prepare_with("/bin/echo", &dir, 7, 1).unwrap();
        // O fork de outro teste pode segurar por um instante o arquivo recém-escrito.
        let out = loop {
            let mut cmd = std::process::Command::new(command_path(&dir, 7));
            match cmd.args(["1", "terminou", "a  b"]).output() {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                out => break out.unwrap(),
            }
        };
        let want = format!("avisar {} 7 1 terminou a  b\n", dir.display());
        assert_eq!(String::from_utf8_lossy(&out.stdout), want);
    }

    #[test]
    fn long_summaries_are_cut_between_letters() {
        assert_eq!(clip(&"ç".repeat(LIMIT + 5)).chars().count(), LIMIT + 1);
    }
}
