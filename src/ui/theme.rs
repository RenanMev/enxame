//! Paleta e fontes. Cinzas zinc; cor só quando ela informa um estado.

use std::borrow::Cow;

use gpui::{px, rgb, App, Hsla};
use gpui_component::{Theme, ThemeMode};

macro_rules! colors {
    ($($name:ident = $hex:literal;)*) => {
        $(#[inline] pub fn $name() -> Hsla { rgb($hex).into() })*
    };
}

colors! {
    base = 0x0b0b0c;
    // Igual ao fundo: só uma linha separa a barra lateral do conteúdo.
    sidebar = 0x0b0b0c;
    raised = 0x131314;
    hover = 0x19191b;
    selected = 0x202022;
    line = 0x1c1c1e;
    line_strong = 0x2d2d30;
    text = 0xdededf;
    muted = 0x97979c;
    faint = 0x8b8b91;
    accent = 0xdededf;
    accent_hover = 0xc4c4c8;
    on_accent = 0x0b0b0c;
    // As duas únicas cores: verde é pronto ou adicionado; coral, atenção ou removido.
    green = 0x8db89a;
    coral = 0xd99a88;
    added_bg = 0x121b15;
    removed_bg = 0x1f1513;
}

pub const UI_FONT: &str = "Inter";
pub const MONO: &str = "JetBrains Mono";

pub fn init(cx: &mut App) {
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../../assets/fonts/Inter-Regular.otf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Inter-Medium.otf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/JetBrainsMono-Bold.ttf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/JetBrainsMono-Italic.ttf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/JetBrainsMono-BoldItalic.ttf")),
    ];
    cx.text_system().add_fonts(fonts).expect("fontes embutidas");

    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |t| {
        t.font_family = UI_FONT.into();
        t.mono_font_family = MONO.into();
        t.font_size = px(14.);
        t.focus_ring = false;
        t.radius = px(6.);
        t.radius_lg = px(10.);
        let c = &mut t.colors;
        c.background = base();
        c.foreground = text();
        c.border = line();
        c.input = line_strong();
        c.ring = faint();
        c.caret = accent();
        c.selection = line_strong();
        c.muted = raised();
        c.muted_foreground = faint();
        c.primary = accent();
        c.primary_hover = accent_hover();
        c.primary_active = accent();
        c.primary_foreground = on_accent();
        c.popover = raised();
        c.popover_foreground = text();
        c.title_bar = base();
        c.title_bar_border = line();
        c.window_border = line_strong();
        c.switch = line_strong();
        // Escuro, porque o trilho ligado é quase branco.
        c.switch_thumb = sidebar();
        c.scrollbar_thumb = line_strong();
        c.scrollbar_thumb_hover = faint();
    });
}
