//! Paleta e fontes. Neutros quentes, um só destaque: mel.

use std::borrow::Cow;

use gpui::{px, rgb, App, Hsla};
use gpui_component::{Theme, ThemeMode};

macro_rules! colors {
    ($($name:ident = $hex:literal;)*) => {
        $(#[inline] pub fn $name() -> Hsla { rgb($hex).into() })*
    };
}

colors! {
    base = 0x141513;
    side = 0x1a1b19;
    raised = 0x232521;
    hover = 0x262824;
    selected = 0x2e302b;
    line = 0x2b2d28;
    line_strong = 0x3d4039;
    text = 0xe8e5dc;
    muted = 0xa3a196;
    faint = 0x87857b;
    honey = 0xe9b44c;
    honey_hover = 0xf3c566;
    on_honey = 0x1e1804;
    green = 0x8fc78a;
    coral = 0xf08a7b;
    added_bg = 0x1c2a1c;
    removed_bg = 0x321e1b;
}

pub const UI_FONT: &str = "Inter";
pub const MONO: &str = "JetBrains Mono";

pub fn init(cx: &mut App) {
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../../assets/fonts/Inter-Regular.otf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Inter-Medium.otf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Inter-SemiBold.otf")),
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
        c.ring = honey();
        c.caret = honey();
        c.selection = rgb(0x5a4c22).into();
        c.muted = raised();
        c.muted_foreground = faint();
        c.primary = honey();
        c.primary_hover = honey_hover();
        c.primary_active = honey();
        c.primary_foreground = on_honey();
        c.popover = raised();
        c.popover_foreground = text();
        c.title_bar = side();
        c.title_bar_border = line();
        c.window_border = line_strong();
        c.switch = line_strong();
        c.switch_thumb = text();
        c.scrollbar_thumb = line_strong();
        c.scrollbar_thumb_hover = faint();
    });
}
