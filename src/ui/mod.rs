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
mod shell;
pub mod theme;
mod usage;
pub mod widgets;
pub mod workspace;

/// Atalhos de começar um terminal: issues e pedidos salvos.
pub fn bind_start_keys(cx: &mut gpui::App) {
    issues::bind_keys(cx);
    prompts::bind_keys(cx);
}
