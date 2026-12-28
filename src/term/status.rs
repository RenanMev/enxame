//! Deduz o que o agente está fazendo só pelo comportamento do terminal, para
//! funcionar com qualquer CLI: escrevendo sem parar é trabalho; silêncio depois
//! disso é fim de vez, ou uma pergunta se a tela mostrar uma.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Idle,
    Working,
    NeedsReply,
    Done,
    Exited(i32),
}

const QUIET: Duration = Duration::from_millis(1800);
const WARMUP: Duration = Duration::from_millis(1000);
const ECHO: Duration = Duration::from_millis(350);

#[derive(Debug)]
pub struct Tracker {
    pub status: Status,
    burst_start: Option<Instant>,
    last_output: Option<Instant>,
    last_input: Option<Instant>,
    /// Desde quando a tela mostra uma pergunta sem ficar em silêncio.
    asking_since: Option<Instant>,
}

impl Default for Tracker {
    fn default() -> Self {
        Self {
            status: Status::Idle,
            burst_start: None,
            last_output: None,
            last_input: None,
            asking_since: None,
        }
    }
}

impl Tracker {
    /// Tecla do usuário ou redimensionamento: o que o programa redesenhar logo
    /// em seguida é eco, não trabalho.
    pub fn input(&mut self, now: Instant) {
        self.last_input = Some(now);
        self.asking_since = None;
        if matches!(self.status, Status::NeedsReply | Status::Done) {
            self.status = Status::Idle;
        }
    }

    /// Mudar o tamanho só redesenha: uma pergunta aberta continua aberta.
    pub fn resized(&mut self, now: Instant) {
        self.last_input = Some(now);
    }

    /// Pergunta respondida pelo app: o agente volta ao trabalho; o silêncio
    /// seguinte decide se terminou ou se perguntou outra vez.
    pub fn answered(&mut self, now: Instant) {
        self.input(now);
        self.status = Status::Working;
        self.last_output = Some(now);
    }

    pub fn output(&mut self, now: Instant) {
        if matches!(self.status, Status::Exited(_)) {
            return;
        }
        self.last_output = Some(now);
        if self.last_input.is_some_and(|t| now - t < ECHO) {
            return;
        }
        let start = *self.burst_start.get_or_insert(now);
        // Com uma pergunta aberta, quem diz se ela sumiu é a tela, em `tick`.
        if now - start >= WARMUP && self.status != Status::NeedsReply {
            self.status = Status::Working;
        }
    }

    pub fn exit(&mut self, code: i32) {
        self.status = Status::Exited(code);
    }

    pub fn seen(&mut self) {
        if self.status == Status::Done {
            self.status = Status::Idle;
        }
    }

    /// `true` enquanto ainda houver silêncio a esperar.
    pub fn pending(&self) -> bool {
        self.last_output.is_some() && !matches!(self.status, Status::Exited(_))
    }

    pub fn tick(&mut self, now: Instant, screen: impl FnOnce() -> String) {
        let Some(last) = self.last_output else { return };
        if matches!(self.status, Status::Exited(_)) {
            return;
        }
        if now - last < QUIET {
            // O Claude pisca um sinal acima da pergunta: o silêncio nunca chega.
            if super::question::read(&screen()).is_none() {
                self.asking_since = None;
                if self.status == Status::NeedsReply {
                    self.status = Status::Working;
                }
            } else if now - *self.asking_since.get_or_insert(now) >= QUIET {
                self.status = Status::NeedsReply;
            }
            return;
        }
        self.asking_since = None;
        self.last_output = None;
        self.burst_start = None;
        if asks_for_reply(&screen()) {
            self.status = Status::NeedsReply;
        } else if self.status == Status::Working {
            self.status = Status::Done;
        }
    }
}

/// Reconhece menus de aprovação e perguntas de sim ou não no fim da tela. Uma
/// pergunta já respondida continua visível mais acima e não conta.
pub fn asks_for_reply(screen: &str) -> bool {
    // O que ganha botões também não pode receber um Enter por engano.
    if super::question::read(screen).is_some() {
        return true;
    }
    let numbered = |l: &str| {
        let rest = l.trim_start_matches(|c: char| c.is_ascii_digit());
        rest.len() < l.len() && rest.starts_with(['.', ')'])
    };
    // Linhas de texto comum entre a pergunta e o fim da tela.
    let mut below = 0;
    for line in screen.lines().rev() {
        let l = line.trim_matches(|c: char| {
            c.is_whitespace() || c == '|' || ('\u{2500}'..='\u{257f}').contains(&c)
        });
        if l.is_empty() {
            continue;
        }
        let selected = l
            .strip_prefix(['❯', '›', '▶', '>', '→'])
            .is_some_and(|rest| numbered(rest.trim_start()));
        let low = l.to_lowercase();
        let asks = [
            "(y/n)",
            "[y/n]",
            "(s/n)",
            "[s/n]",
            "(y/n/a)",
            "[y/n/t]",
            // Rodapé dos menus de escolha dos CLIs.
            "enter to confirm",
            "enter to select",
            "enter to continue",
        ];
        if selected || asks.iter().any(|p| low.contains(p)) {
            return true;
        }
        if !numbered(l) {
            below += 1;
            if below > 2 {
                return false;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &mut Tracker, start: Instant, from: u64, to: u64) {
        for ms in (from..=to).step_by(100) {
            t.output(start + Duration::from_millis(ms));
        }
    }

    #[test]
    fn working_then_done_then_seen() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 2000);
        assert_eq!(t.status, Status::Working);
        t.tick(s + Duration::from_millis(3000), String::new);
        assert_eq!(t.status, Status::Working, "ainda não passou silêncio suficiente");
        t.tick(s + Duration::from_millis(3900), String::new);
        assert_eq!(t.status, Status::Done);
        assert!(!t.pending());
        t.seen();
        assert_eq!(t.status, Status::Idle);
    }

    #[test]
    fn typing_is_not_work() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        for i in 0..40 {
            let now = s + Duration::from_millis(i * 100);
            t.input(now);
            t.output(now + Duration::from_millis(10));
        }
        assert_eq!(t.status, Status::Idle);
    }

    #[test]
    fn question_wins_and_is_cleared_by_input() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 300);
        let menu = "Do you want to proceed?\n❯ 1. Yes\n  2. No\n";
        t.tick(s + Duration::from_millis(2500), || menu.into());
        assert_eq!(t.status, Status::NeedsReply);
        t.input(s + Duration::from_millis(3000));
        assert_eq!(t.status, Status::Idle);
    }

    #[test]
    fn a_question_counts_even_if_the_screen_keeps_blinking() {
        // Como o Claude Code 2.1.358 mostra, com um sinal piscando mais acima.
        let menu = " Bash command\n Run shell command\n │ npm test\n \
                    A variable in this command can't be checked before it runs\n \
                    Do you want to proceed?\n ❯ 1. Yes\n   \
                    2. Yes, and switch to auto mode · auto mode handles these prompts for you\n   \
                    3. No\n tab to amend · ctrl+x r to report unwanted prompt · esc to cancel";
        let (mut t, s) = (Tracker::default(), Instant::now());
        let mut blink = |from: u64, to: u64, screen: &str| {
            for ms in (from..to).step_by(400) {
                let now = s + Duration::from_millis(ms);
                t.output(now);
                t.tick(now + Duration::from_millis(100), || screen.into());
            }
            t.status
        };
        assert_eq!(blink(0, 1600, menu), Status::Working, "pode estar só passando");
        assert_eq!(blink(1600, 4000, menu), Status::NeedsReply);
        assert_eq!(blink(4000, 8000, menu), Status::NeedsReply, "não pisca o aviso");
        assert_eq!(blink(8000, 8400, "● Rodando…"), Status::Working);
    }

    #[test]
    fn prompt_detection() {
        assert!(asks_for_reply("│ ❯ 1. Yes │"));
        assert!(asks_for_reply("› 1. Allow once"));
        assert!(asks_for_reply("Apply patch? [y/N]"));
        assert!(asks_for_reply(
            "╭──╮\n│ ❯ 1. Sim │\n│ 2. Não │\n│ 3. Sempre │\n╰──╯\n Esc to cancel"
        ));
        let answered = "❯ 1. Sim\n  2. Não\n✻ Pensando… 2s\n● Pronto.\n> \n";
        assert!(!asks_for_reply(answered), "pergunta já respondida");
        assert!(!asks_for_reply("❯ \n"));
        assert!(!asks_for_reply("> escreva algo\n1. item comum"));
    }
}
