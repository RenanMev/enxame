mod archive;
pub mod attention;
mod board;
mod commands;
mod compare;
mod conflict;
mod control;
pub mod delivery;
mod diff;
pub mod flows;
mod guests;
mod harnesses;
#[cfg(test)]
mod harnesses_tests;
mod issues;
mod kanban;
mod kanban_forms;
mod modals;
pub mod motion;
mod palette;
mod panels;
pub mod prefs;
mod prompts;
mod runs;
#[cfg(test)]
mod runs_tests;
mod shell;
#[cfg(test)]
mod shell_tests;
pub mod theme;
mod usage;
pub mod widgets;
pub mod workspace;

/// Todos os atalhos do app. Os testes usam os mesmos.
pub fn bind_keys(cx: &mut gpui::App) {
    crate::term::bind_keys(cx);
    workspace::bind_keys(cx);
    flows::bind_keys(cx);
    delivery::bind_keys(cx);
    issues::bind_keys(cx);
    prompts::bind_keys(cx);
    attention::bind_keys(cx);
}
