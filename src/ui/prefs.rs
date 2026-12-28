//! O que a janela lembra entre uma abertura e outra.

use std::{collections::BTreeSet, path::Path};

use serde::{Deserialize, Serialize};

pub const FILE: &str = "janela.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    pub sidebar_open: bool,
    pub sidebar_width: f32,
    pub changes_open: bool,
    pub changes_width: f32,
    /// O terminal que estava à frente.
    pub active: Option<i64>,
    /// Projetos recolhidos.
    pub collapsed: BTreeSet<i64>,
    /// O que a pessoa escolheu por último no formulário de novo terminal.
    pub last_harness: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            width: 1320.,
            height: 820.,
            maximized: false,
            sidebar_open: true,
            sidebar_width: 264.,
            changes_open: false,
            changes_width: 440.,
            active: None,
            collapsed: BTreeSet::new(),
            last_harness: None,
        }
    }
}

impl Prefs {
    /// Um arquivo ausente ou estragado só devolve o padrão: nada aqui é insubstituível.
    pub fn load(folder: &Path) -> Self {
        let text = std::fs::read_to_string(folder.join(FILE)).unwrap_or_default();
        let mut p: Self = serde_json::from_str(&text).unwrap_or_default();
        p.width = p.width.clamp(720., 10_000.);
        p.height = p.height.clamp(460., 10_000.);
        p.sidebar_width = p.sidebar_width.clamp(200., 420.);
        p.changes_width = p.changes_width.clamp(300., 4_000.);
        p
    }

    pub fn save(&self, folder: &Path) -> anyhow::Result<()> {
        // Troca de uma vez: fechar no meio da escrita não deixa metade do arquivo.
        let draft = folder.join(format!("{FILE}.novo"));
        std::fs::write(&draft, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(draft, folder.join(FILE))?;
        Ok(())
    }
}

/// A janela passou de `from` para `to` só por somar a sombra dos dois lados?
pub fn grew_by_shadow(from: (f32, f32), to: (f32, f32), shadow: f32) -> bool {
    let near = |a: f32, b: f32| (a - b).abs() < 1.;
    shadow > 0. && near(to.0 - from.0, shadow) && near(to.1 - from.1, shadow)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_shadow_is_undone() {
        let saved = (1320., 820.);
        assert!(grew_by_shadow(saved, (1360., 860.), 40.));
        assert!(!grew_by_shadow(saved, saved, 40.));
        assert!(!grew_by_shadow(saved, (1360., 820.), 40.));
        assert!(!grew_by_shadow(saved, (1500., 900.), 40.));
        assert!(!grew_by_shadow(saved, saved, 0.));
    }

    #[test]
    fn survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Prefs::load(dir.path()), Prefs::default());
        let p = Prefs {
            sidebar_open: false,
            active: Some(7),
            collapsed: [2, 5].into(),
            last_harness: Some("codex".into()),
            ..Default::default()
        };
        p.save(dir.path()).unwrap();
        assert_eq!(Prefs::load(dir.path()), p);
    }

    #[test]
    fn bad_files_do_not_break_the_window() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "{ metade").unwrap();
        assert_eq!(Prefs::load(dir.path()), Prefs::default());
        std::fs::write(dir.path().join(FILE), r#"{"width": 3, "sidebar_width": 9000}"#).unwrap();
        let p = Prefs::load(dir.path());
        assert_eq!((p.width, p.sidebar_width), (720., 420.));
    }
}
