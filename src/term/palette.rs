//! Cores do terminal.

use alacritty_terminal::{
    term::color::Colors,
    vte::ansi::{Color, NamedColor},
};
use gpui::{rgb, Hsla};

pub const FOREGROUND: u32 = 0xd6d6d8;
pub const BACKGROUND: u32 = 0x0b0b0c;
pub const CURSOR: u32 = 0xdededf;

const ANSI: [u32; 16] = [
    0x202022, 0xd98880, 0x8db89a, 0xcdb27c, 0x8ba6cb, 0xb39bc6, 0x84b3b5, 0xcfcfd4, 0x7e7e85,
    0xe8a29a, 0xa8cdb3, 0xdcc698, 0xa8bfde, 0xc8b4d8, 0xa2cbcc, 0xf2f2f4,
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
        257 => BACKGROUND,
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
