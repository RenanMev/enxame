//! Contrato optativo: nenhum arquivo do CLI ou do projeto é alterado.
use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use super::Harness;
use crate::sys;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Checked {
    pub program: PathBuf,
    pub version: String,
    /// Também percebe uma atualização que substitui o arquivo sem mudar o caminho.
    #[serde(default)]
    pub stamp: Option<(u64, u64)>,
}

/// Só a versão instalada e conferida. Não presume compatibilidade com futuras versões.
pub fn supports(h: &Harness, version: &str) -> bool {
    h.is_official() && h.id == "claude" && version == "2.1.358 (Claude Code)"
}

/// A ativação registra o caminho real: trocar o programa exige conferir novamente.
pub fn checked(h: &Harness, program: &Path, version: &str) -> Option<Checked> {
    if !supports(h, version) {
        return None;
    }
    let program = sys::canonicalize(program).ok()?;
    Some(Checked { stamp: stamp(&program), program, version: version.into() })
}

fn stamp(program: &Path) -> Option<(u64, u64)> {
    let meta = program.metadata().ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((meta.len(), modified.as_nanos().try_into().ok()?))
}

/// Prepara um plugin local do Enxame e soma sua opção aos argumentos já escolhidos.
/// Retorna false sem tocar em nada quando a opção está desligada ou mudou de programa.
pub fn inject(
    h: &Harness,
    program: &Path,
    data: &Path,
    exe: &Path,
    args: &mut Vec<String>,
) -> Result<bool> {
    let Some(check) = &h.observe else { return Ok(false) };
    if !supports(h, &check.version)
        || sys::canonicalize(program).ok().as_ref() != Some(&check.program)
        || check.stamp.is_none()
        || stamp(program) != check.stamp
    {
        return Ok(false);
    }
    if args.iter().any(|a| a == "--bare" || a == "--disable-hooks") {
        return Ok(false);
    }
    if !exe.is_absolute() {
        bail!("o comando do Enxame precisa de caminho absoluto");
    }
    let plugin = data.join("observe/claude");
    std::fs::create_dir_all(plugin.join(".claude-plugin"))?;
    std::fs::create_dir_all(plugin.join("hooks"))?;
    let manifest = serde_json::json!({"name":"enxame-observe","version":"1.0.0","description":"Sinais locais para a aba do Enxame"});
    std::fs::write(plugin.join(".claude-plugin/plugin.json"), serde_json::to_vec(&manifest)?)?;
    let hooks: serde_json::Map<String, serde_json::Value> = [
        "SessionStart",
        "UserPromptSubmit",
        "PermissionRequest",
        "Stop",
        "SubagentStop",
    ]
    .into_iter()
    .map(|event| {
        let command =
            format!("{} observar claude {event}", crate::text::shell_quote(&sys::shell_path(exe)));
        (
            event.into(),
            serde_json::json!([{"hooks":[{"type":"command","command":command,"timeout":3}]}]),
        )
    })
    .collect();
    std::fs::write(
        plugin.join("hooks/hooks.json"),
        serde_json::to_vec(&serde_json::json!({"hooks":hooks}))?,
    )?;
    args.splice(0..0, ["--plugin-dir".into(), plugin.to_string_lossy().into_owned()]);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_and_moved_programs_preserve_all_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("claude");
        std::fs::write(&program, "").unwrap();
        let mut h = super::super::builtin().remove(0);
        let original = vec!["--settings".into(), "pessoal.json".into(), "meu pedido".into()];
        let mut args = original.clone();
        assert!(!inject(&h, &program, dir.path(), Path::new("/enxame"), &mut args).unwrap());
        assert_eq!(args, original);
        h.observe = checked(&h, &program, "2.1.358 (Claude Code)");
        let moved = dir.path().join("outro");
        std::fs::write(&moved, "").unwrap();
        assert!(!inject(&h, &moved, dir.path(), Path::new("/enxame"), &mut args).unwrap());
        assert_eq!(args, original);
        assert!(inject(&h, &program, dir.path(), Path::new("/enxame"), &mut args).unwrap());
        assert_eq!(&args[2..], &original);
        std::fs::write(&program, "programa atualizado").unwrap();
        assert!(
            !inject(&h, &program, dir.path(), Path::new("/enxame"), &mut original.clone()).unwrap()
        );
        let hooks =
            std::fs::read_to_string(dir.path().join("observe/claude/hooks/hooks.json")).unwrap();
        assert!(!hooks.contains("decision") && !hooks.contains("SENTINELA"));
        assert!(!hooks.contains("--allowedTools"));
        h.observe = None;
        assert!(
            !inject(&h, &program, dir.path(), Path::new("/enxame"), &mut original.clone()).unwrap()
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("observe/claude/hooks/hooks.json")).unwrap(),
            hooks
        );
    }

    #[test]
    fn disabling_preserves_the_persons_existing_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("claude");
        std::fs::write(&program, "").unwrap();
        let mut all = super::super::builtin();
        all[0].args = vec!["--settings".into(), "minhas-opcoes.json".into()];
        all[0].subscription_only = false;
        let original = all.clone();
        let file = dir.path().join("harnesses.json");
        all[0].observe = checked(&all[0], &program, "2.1.358 (Claude Code)");
        super::super::save(&file, &all).unwrap();
        let mut loaded = super::super::load(&file).unwrap();
        assert!(loaded[0].observe.is_some());
        loaded[0].observe = None;
        super::super::save(&file, &loaded).unwrap();
        assert_eq!(super::super::load(&file).unwrap(), original);
    }

    #[test]
    fn only_a_checked_contract_can_be_enabled_and_old_configuration_is_off() {
        let h: Harness = serde_json::from_str(r#"{"id":"claude","command":"claude"}"#).unwrap();
        assert!(h.observe.is_none());
        assert!(supports(&h, "2.1.358 (Claude Code)"));
        assert!(!supports(&h, "2.1.359 (Claude Code)"));
        let codex = super::super::builtin().remove(1);
        assert!(!supports(&codex, "codex-cli 0.180.0"));
    }
}
