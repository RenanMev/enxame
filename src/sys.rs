//! O que muda de um sistema para outro. O resto do app não pergunta em qual está.

#[cfg(unix)]
#[path = "sys/unix.rs"]
mod os;
#[cfg(windows)]
#[path = "sys/windows.rs"]
mod os;

pub use os::*;

/// O nome de um programa sem a pasta e, no Windows, sem a extensão.
pub fn program_name(program: &std::path::Path) -> &str {
    let name = program.file_name().and_then(|n| n.to_str()).unwrap_or("");
    match name.rsplit_once('.') {
        Some((stem, end)) if RUNNABLE.iter().any(|r| r.eq_ignore_ascii_case(end)) => stem,
        _ => name,
    }
}
