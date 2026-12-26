//! Uso das assinaturas, no rodapé da barra lateral: um número por agente, e os limites
//! de cada um ao clicar.

use std::time::{Duration, Instant};

use gpui::{div, prelude::*, px, relative, AnimationExt, Context, Hsla, Window};

use super::{motion, theme::*, widgets::*, workspace::*};
use crate::{
    harness,
    usage::{self, Limit},
};

const EVERY: Duration = Duration::from_secs(5 * 60);
/// Clicar pede números novos, mas não a cada clique.
const FRESH: Duration = Duration::from_secs(30);
const HIGH: u32 = 90;

struct Agent {
    id: String,
    name: String,
    limits: Vec<Limit>,
}

#[derive(Default)]
pub struct Usage {
    agents: Vec<Agent>,
    /// Agentes que já avisaram estar no fim; saem quando o limite recomeça.
    warned: std::collections::HashSet<String>,
    open: bool,
    reading: bool,
    read_at: Option<Instant>,
}

impl Workspace {
    pub fn start_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_usage(Duration::ZERO, cx);
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh_usage(EVERY, cx);
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(EVERY).await;
            let alive = this.update_in(cx, |this, window, cx| {
                if window.is_window_active() {
                    this.refresh_usage(FRESH, cx);
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
    }

    /// Lê de novo se o que está na tela tiver mais que `age`.
    fn refresh_usage(&mut self, age: Duration, cx: &mut Context<Self>) {
        if self.usage.reading || self.usage.read_at.is_some_and(|t| t.elapsed() < age) {
            return;
        }
        let ask: Vec<_> = self.harnesses.iter().filter(|h| usage::supports(h)).cloned().collect();
        self.usage.reading = true;
        cx.spawn(async move |this, cx| {
            let jobs: Vec<_> = ask
                .into_iter()
                .map(|h| {
                    cx.background_spawn(async move {
                        let limits = usage::read(&h, harness::login_path());
                        (h, limits)
                    })
                })
                .collect();
            let mut read = vec![];
            for job in jobs {
                read.push(job.await);
            }
            this.update(cx, |this, cx| {
                this.usage.reading = false;
                this.usage.read_at = Some(Instant::now());
                // Sem resposta agora, o agente sai: um número velho enganaria.
                this.usage.agents.clear();
                for (h, limits) in read {
                    let Ok(limits) = limits else { continue };
                    let top = usage::tightest(&limits).filter(|l| l.used >= HIGH).cloned();
                    let fresh = match &top {
                        Some(_) => this.usage.warned.insert(h.id.clone()),
                        None => {
                            this.usage.warned.remove(&h.id);
                            false
                        }
                    };
                    if let Some(l) = top.filter(|_| fresh) {
                        let back = l.returns(usage::today()).map(|r| format!(" Volta: {r}."));
                        let text = format!(
                            "{}: {} em {}%.{}",
                            h.name,
                            l.name.to_lowercase(),
                            l.used,
                            back.unwrap_or_default()
                        );
                        this.say(text, false, cx);
                    }
                    this.usage.agents.push(Agent { id: h.id, name: h.name, limits });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// O resumo e os limites trocam de altura no mesmo lugar. Sem números ainda, a faixa
    /// existe com altura zero, e cresce quando eles chegam em vez de empurrar a lista.
    pub fn render_usage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let agents = &self.usage.agents;
        let (open, some) = (self.usage.open, !agents.is_empty());
        let today = usage::today();
        let summary =
            div().h(px(SUMMARY)).flex().gap(px(16.)).children(agents.iter().filter_map(|a| {
                let top = usage::tightest(&a.limits)?;
                // “Claude Code” não cabe em meia barra; a primeira palavra basta.
                let short = a.name.split(' ').next().unwrap_or(&a.name).to_string();
                Some(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(
                            line_of_text()
                                .children(agent_icon(&a.id).map(|i| i.size(px(12.))))
                                .child(div().flex_1().min_w_0().truncate().child(short))
                                .child(number(top.used)),
                        )
                        .child(bar(format!("resumo-{}", a.id), top.used)),
                )
            }));
        let height: f32 = agents.iter().map(|a| LINE + a.limits.len() as f32 * (LINE + 5.)).sum();
        let height = height + 10. * agents.len().saturating_sub(1) as f32;
        let details = div().flex().flex_col().gap(px(10.)).children(agents.iter().map(|a| {
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    line_of_text()
                        .text_color(muted())
                        .children(agent_icon(&a.id).map(|i| i.size(px(12.))))
                        .child(a.name.clone()),
                )
                .children(a.limits.iter().map(|l| {
                    line_of_text()
                        .gap(px(8.))
                        .child(div().w(px(56.)).flex_none().truncate().child(l.name.clone()))
                        .child(bar(format!("{}-{}", a.id, l.name), l.used).flex_1())
                        .child(number(l.used).w(px(32.)))
                        .child(
                            div()
                                .w(px(36.))
                                .flex_none()
                                .text_right()
                                .child(l.returns(today).unwrap_or_default()),
                        )
                }))
        }));
        div()
            .id("uso")
            .flex_none()
            .mx(px(8.))
            .px(px(10.))
            .rounded(px(7.))
            .text_size(px(11.))
            .line_height(px(LINE))
            .text_color(faint())
            .when(some, |d| {
                d.cursor_pointer()
                    .tab_index(0)
                    .focus_visible(ring)
                    .hover(|s| s.bg(hover()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.usage.open = !this.usage.open;
                        if this.usage.open {
                            this.refresh_usage(FRESH, cx);
                        }
                        cx.notify();
                    }))
            })
            .when(some && !open, |d| {
                d.tooltip(tip("Uso da assinatura. Clique para ver os limites"))
            })
            .child(motion::swap("uso-resumo", SUMMARY, some && !open, summary))
            .child(motion::swap("uso-limites", height, some && open, details))
            .with_spring("uso-chega", motion::toggle(some), |d, t| {
                d.py(px(8. * t.max(0.))).opacity(t.clamp(0., 1.))
            })
    }
}

const LINE: f32 = 18.;
/// Uma linha de texto e a barra embaixo.
const SUMMARY: f32 = LINE + 7.;

fn line_of_text() -> gpui::Div {
    div().flex_none().h(px(LINE)).flex().items_center().gap(px(6.))
}

fn tone(used: u32) -> Hsla {
    if used >= HIGH {
        coral()
    } else {
        muted()
    }
}

fn number(used: u32) -> gpui::Div {
    div().flex_none().text_right().text_color(tone(used)).child(format!("{used}%"))
}

/// A barra desliza até o número novo, em vez de saltar.
fn bar(id: String, used: u32) -> gpui::Div {
    div().h(px(2.)).rounded_full().bg(line_strong()).child(
        div().h_full().rounded_full().bg(tone(used)).with_spring(
            gpui::SharedString::from(id),
            motion::glide(used.min(100) as f32 / 100.),
            |d, w| d.w(relative(w.clamp(0., 1.))),
        ),
    )
}
