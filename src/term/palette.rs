//! Cores do terminal.

use alacritty_terminal::{
    term::color::Colors,
    vte::ansi::{Color, NamedColor},
};
use gpui::{rgb, Hsla};

pub const FOREGROUND: u32 = 0xd8d5cc;
pub const BACKGROUND: u32 = 0x141513;
pub const CURSOR: u32 = 0xe9b44c;

const ANSI: [u32; 16] = [
    0x2a2c28, 0xe8756a, 0x8fc78a, 0xe5b95c, 0x7fa9d9, 0xc795cf, 0x74c0b5, 0xc9c6bc,
    0x6d7069, 0xf5938a, 0xa9dba4, 0xf3cd7d, 0x9fc1ea, 0xdab0e0, 0x94d6cc, 0xf3f0e7,
];

pub fn default_rgb(index: usize) -> u32 {
    match index {
        0..=15 => ANSI[index],
        16..=231 => {
            let i = index - 16;
            let level = |v: usize| if v == 0 { 0 } else { 55 + 40 * v as u32 };
            (level(i / 36) << 16) | (level(i / 6 % 6) << 8) | level(i % 6)
        }
        232..=255 => {
            let v = 8 + 10 * (index as u32 - 232);
            (v << 16) | (v << 8) | v
        }
        257 | 268 => BACKGROUND,
        258 => CURSOR,
        // Variantes "dim": a opacidade é aplicada na hora de desenhar.
        259..=266 => ANSI[index - 259],
        _ => FOREGROUND,
    }
}

pub fn resolve(color: Color, overrides: &Colors) -> Hsla {
    let index = match color {
        Color::Spec(c) => {
            return rgb((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32).into();
        }
        Color::Named(name) => name as usize,
        Color::Indexed(i) => i as usize,
    };
    match overrides[index] {
        Some(c) => rgb((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32).into(),
        None => rgb(default_rgb(index)).into(),
    }
}

pub fn is_default_background(color: Color) -> bool {
    color == Color::Named(NamedColor::Background)
}
