//! Movimento da interface. Curto e sem quicar: explica o que mudou e sai da frente.
//! As molas podem ser interrompidas no meio, então cliques seguidos não dão salto.

use std::{f32::consts::TAU, time::Duration};

use gpui::{
    div, prelude::*, px, Animation, AnimationExt, AnyElement, ElementId, SpringAnimation,
    SpringConfig,
};

use super::{theme::*, widgets::*};
use crate::term::Status;

/// Amortecimento crítico: chega ao destino sem passar dele.
fn spring(stiffness: f32) -> SpringConfig {
    SpringConfig { stiffness, damping: 2. * stiffness.sqrt(), mass: 1. }
}

/// Entrar leva uns 300 ms; sair é mais rápido.
fn pace(entering: bool) -> SpringConfig {
    spring(if entering { 620. } else { 1200. })
}

/// Mola de 0 a 1 que acompanha um estado ligado ou desligado.
pub fn toggle(on: bool) -> SpringAnimation<f32> {
    SpringAnimation::new(pace(on)).to(if on { 1. } else { 0. })
}

/// Mola que parte de 0 quando o elemento aparece, ou já nasce pronta.
pub fn arrive(animate: bool) -> SpringAnimation<f32> {
    SpringAnimation::new(pace(true)).to(1.).from(if animate { 0. } else { 1. })
}

/// Mola que leva uma medida até o valor novo, sem passar dele.
pub fn glide(to: f32) -> SpringAnimation<f32> {
    SpringAnimation::new(spring(170.)).to(to).with_epsilon(0.002)
}

/// Mostra o conteúdo até `height`; o que passa disso fica cortado e sem clique.
pub fn reveal(
    id: impl Into<ElementId>,
    height: f32,
    open: bool,
    content: impl IntoElement,
) -> impl IntoElement {
    let target = if open { height } else { 0. };
    div().flex_none().overflow_hidden().child(content).with_spring(
        id,
        SpringAnimation::new(pace(open)).to(target).with_epsilon(0.2),
        |d, h| d.h(px(h.max(0.))),
    )
}

/// Um `reveal` para dois conteúdos que trocam no mesmo lugar: cada um só aparece na
/// segunda metade do caminho, para nunca se lerem os dois juntos.
pub fn swap(
    id: &'static str,
    height: f32,
    open: bool,
    content: impl IntoElement,
) -> impl IntoElement {
    let faded = div()
        .child(content)
        .with_spring("esmaece", toggle(open), |d, t| d.opacity((2. * t - 1.).clamp(0., 1.)));
    reveal(id, height, open, div().id(id).child(faded))
}

/// Um painel que acabou de abrir desliza `from` pixels até o lugar. Só o conteúdo se
/// move: a largura muda de uma vez, para não redimensionar o terminal a cada quadro.
pub fn slide(
    id: impl Into<ElementId>,
    from: f32,
    animate: bool,
    content: impl IntoElement,
) -> impl IntoElement {
    div().relative().size_full().child(content).with_spring(id, arrive(animate), move |d, t| {
        d.left(px(from * (1. - t))).opacity(t.clamp(0., 1.))
    })
}

/// O ponto respira enquanto o terminal trabalha e solta uma onda, uma vez só,
/// quando ele passa a precisar da pessoa. O elemento de fora precisa ter um id próprio.
pub fn live_mark(status: Option<Status>, awake: bool) -> AnyElement {
    let mark = div().relative().child(status_mark(status));
    match status {
        // Parado em segundo plano: ninguém está olhando, e cada quadro custa.
        Some(Status::Working) if awake => mark
            .with_animation(
                "respira",
                Animation::new(Duration::from_millis(1800)).repeat_synced().with_max_fps(20.),
                |d, t| d.opacity(0.76 + 0.24 * (t * TAU).cos()),
            )
            .into_any_element(),
        Some(Status::NeedsReply) => mark
            .child(div().absolute().rounded_full().border_1().border_color(coral()).with_animation(
                "onda",
                Animation::new(Duration::from_millis(700)).with_easing(gpui::ease_out_quint()),
                |d, t| {
                    let grow = 7. * t;
                    d.top(px(-grow))
                        .left(px(-grow))
                        .size(px(DOT + 2. * grow))
                        .opacity(0.9 * (1. - t))
                },
            ))
            .into_any_element(),
        _ => mark.into_any_element(),
    }
}

/// O sistema pediu menos movimento? Lê a escolha do KDE e a do GTK.
pub fn system_reduces_motion() -> bool {
    let Some(config) = dirs::config_dir() else { return false };
    let read = |file: &str| std::fs::read_to_string(config.join(file)).unwrap_or_default();
    reduces_motion(&read("kdeglobals"))
        || reduces_motion(&read("gtk-4.0/settings.ini"))
        || reduces_motion(&read("gtk-3.0/settings.ini"))
}

fn reduces_motion(settings: &str) -> bool {
    settings.lines().filter_map(|l| l.split_once('=')).any(|(key, value)| {
        let value = value.trim();
        match key.trim() {
            "AnimationDurationFactor" => value.parse::<f32>() == Ok(0.),
            "gtk-enable-animations" => matches!(value, "0" | "false"),
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_system_preference() {
        assert!(reduces_motion("[KDE]\nAnimationDurationFactor=0\n"));
        assert!(reduces_motion("[Settings]\ngtk-enable-animations = false\n"));
        assert!(!reduces_motion("[KDE]\nAnimationDurationFactor=4\n"));
        assert!(!reduces_motion("gtk-enable-animations=true\n"));
        assert!(!reduces_motion(""));
    }
}
