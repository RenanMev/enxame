//! O `enxame.exe` é um programa de console, porque os agentes o chamam no terminal. Aberto
//! pelo menu Iniciar, ele traria uma janela preta junto: este abre o mesmo programa sem ela.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(own) = std::env::current_exe() else { return };
    std::process::Command::new(own.with_file_name("enxame.exe"))
        .args(std::env::args_os().skip(1))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok();
}

#[cfg(not(windows))]
fn main() {}
