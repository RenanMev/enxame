//! Traduz teclas em bytes para o programa do terminal.

use alacritty_terminal::term::TermMode;
use gpui::{Keystroke, Modifiers};

/// `None` quer dizer "é texto comum": segue para a entrada de texto do sistema,
/// que sabe compor acentos.
pub fn encode(key: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let m = key.modifiers;
    if m.platform {
        return None;
    }
    let kitty = mode.contains(TermMode::DISAMBIGUATE_ESC_CODES);
    let code = modifier_code(&m);
    let name = key.key.as_str();

    let csi_u = |cp: u32| {
        Some(
            match code {
                1 => format!("\x1b[{cp}u"),
                _ => format!("\x1b[{cp};{code}u"),
            }
            .into_bytes(),
        )
    };
    let cursor = |letter: char| {
        Some(
            match (code, mode.contains(TermMode::APP_CURSOR)) {
                (1, true) => format!("\x1bO{letter}"),
                (1, false) => format!("\x1b[{letter}"),
                _ => format!("\x1b[1;{code}{letter}"),
            }
            .into_bytes(),
        )
    };
    let tilde = |n: u8| {
        Some(
            match code {
                1 => format!("\x1b[{n}~"),
                _ => format!("\x1b[{n};{code}~"),
            }
            .into_bytes(),
        )
    };
    let fkey = |letter: char| {
        Some(
            match code {
                1 => format!("\x1bO{letter}"),
                _ => format!("\x1b[1;{code}{letter}"),
            }
            .into_bytes(),
        )
    };

    match name {
        "enter" if code == 1 => return Some(b"\r".to_vec()),
        "enter" if kitty => return csi_u(13),
        // Convenção dos CLIs de agente para "nova linha sem enviar".
        "enter" => return Some(b"\x1b\r".to_vec()),
        "tab" if code == 1 => return Some(b"\t".to_vec()),
        "tab" if kitty => return csi_u(9),
        "tab" if m.shift => return Some(b"\x1b[Z".to_vec()),
        "tab" => return Some(b"\t".to_vec()),
        "backspace" if code == 1 => return Some(b"\x7f".to_vec()),
        "backspace" if kitty => return csi_u(127),
        "backspace" if m.alt => return Some(b"\x1b\x7f".to_vec()),
        "backspace" if m.control => return Some(b"\x08".to_vec()),
        "backspace" => return Some(b"\x7f".to_vec()),
        "escape" if kitty => return csi_u(27),
        "escape" => return Some(b"\x1b".to_vec()),
        "up" => return cursor('A'),
        "down" => return cursor('B'),
        "right" => return cursor('C'),
        "left" => return cursor('D'),
        "home" => return cursor('H'),
        "end" => return cursor('F'),
        "insert" => return tilde(2),
        "delete" => return tilde(3),
        "pageup" => return tilde(5),
        "pagedown" => return tilde(6),
        "f1" => return fkey('P'),
        "f2" => return fkey('Q'),
        "f3" => return fkey('R'),
        "f4" => return fkey('S'),
        "f5" => return tilde(15),
        "f6" => return tilde(17),
        "f7" => return tilde(18),
        "f8" => return tilde(19),
        "f9" => return tilde(20),
        "f10" => return tilde(21),
        "f11" => return tilde(23),
        "f12" => return tilde(24),
        _ => {}
    }

    if !m.control && !m.alt {
        return None;
    }
    let ch = if name == "space" { ' ' } else { single_char(name)? };
    // AltGr chega como ctrl+alt e produz um caractere próprio (/, ?, €...).
    if m.control && m.alt {
        if let Some(typed) = key.key_char.as_deref() {
            if !typed.chars().any(char::is_control) && typed != name {
                return Some(typed.as_bytes().to_vec());
            }
        }
    }
    if kitty {
        return csi_u(ch.to_ascii_lowercase() as u32);
    }
    if m.control {
        let byte = match ch.to_ascii_lowercase() {
            c @ 'a'..='z' => c as u8 - b'a' + 1,
            ' ' | '2' | '@' => 0,
            '[' | '3' => 0x1b,
            '\\' | '4' => 0x1c,
            ']' | '5' => 0x1d,
            '^' | '6' => 0x1e,
            '_' | '/' | '7' | '-' => 0x1f,
            '8' => 0x7f,
            _ => return None,
        };
        return Some(if m.alt { vec![0x1b, byte] } else { vec![byte] });
    }
    let mut out = vec![0x1b];
    let ch = if m.shift { ch.to_ascii_uppercase() } else { ch };
    out.extend(ch.to_string().as_bytes());
    Some(out)
}

fn single_char(name: &str) -> Option<char> {
    let mut chars = name.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

fn modifier_code(m: &Modifiers) -> u8 {
    1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(spec: &'static str, mode: TermMode) -> Option<String> {
        encode(&Keystroke::parse(spec).unwrap(), mode).map(|b| String::from_utf8(b).unwrap())
    }

    #[test]
    fn legacy_keys() {
        let n = TermMode::NONE;
        assert_eq!(enc("ctrl-c", n).as_deref(), Some("\x03"));
        assert_eq!(enc("up", n).as_deref(), Some("\x1b[A"));
        assert_eq!(enc("up", TermMode::APP_CURSOR).as_deref(), Some("\x1bOA"));
        assert_eq!(enc("ctrl-right", n).as_deref(), Some("\x1b[1;5C"));
        assert_eq!(enc("shift-tab", n).as_deref(), Some("\x1b[Z"));
        assert_eq!(enc("alt-b", n).as_deref(), Some("\x1bb"));
        assert_eq!(enc("shift-enter", n).as_deref(), Some("\x1b\r"));
        assert_eq!(enc("a", n), None, "letras passam pela composição de acentos");
    }

    #[test]
    fn kitty_disambiguation() {
        let k = TermMode::DISAMBIGUATE_ESC_CODES;
        assert_eq!(enc("escape", k).as_deref(), Some("\x1b[27u"));
        assert_eq!(enc("shift-enter", k).as_deref(), Some("\x1b[13;2u"));
        assert_eq!(enc("ctrl-c", k).as_deref(), Some("\x1b[99;5u"));
        assert_eq!(enc("enter", k).as_deref(), Some("\r"));
        assert_eq!(enc("ctrl-space", k).as_deref(), Some("\x1b[32;5u"));
    }
}
