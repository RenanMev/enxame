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

/// De onde veio o estado. Só o tipo do sinal: nada do que estava na tela fica aqui.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// O programa está escrevendo.
    Output,
    /// Há uma pergunta na tela.
    Question,
    /// O programa parou de escrever. É um palpite: ele pode só estar calado.
    Pause { bell: bool },
    /// O processo saiu.
    Exit(i32),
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
    /// A campainha tocou desde a última entrada. É só um detalhe da pausa.
    bell: bool,
}

impl Default for Tracker {
    fn default() -> Self {
        Self {
            status: Status::Idle,
            burst_start: None,
            last_output: None,
            last_input: None,
            asking_since: None,
            bell: false,
        }
    }
}

impl Tracker {
    /// `None`: nada aconteceu desde a última vez que a pessoa olhou ou digitou.
    pub fn origin(&self) -> Option<Origin> {
        match self.status {
            Status::Idle => None,
            Status::Working => Some(Origin::Output),
            Status::NeedsReply => Some(Origin::Question),
            Status::Done => Some(Origin::Pause { bell: self.bell }),
            Status::Exited(code) => Some(Origin::Exit(code)),
        }
    }

    /// Qualquer programa toca a campainha por qualquer motivo: ela não muda o estado.
    pub fn bell(&mut self, now: Instant) {
        // Logo depois de uma tecla é o próprio shell reclamando dela.
        let echo = self.last_input.is_some_and(|t| now - t < ECHO);
        if !echo && !matches!(self.status, Status::Exited(_)) {
            self.bell = true;
        }
    }

    /// Tecla do usuário ou redimensionamento: o que o programa redesenhar logo
    /// em seguida é eco, não trabalho.
    pub fn input(&mut self, now: Instant) {
        self.last_input = Some(now);
        self.asking_since = None;
        self.bell = false;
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
        // A resposta pode chegar depois de o programa sair.
        if matches!(self.status, Status::Exited(_)) {
            return;
        }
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
            if self.status != Status::Working {
                self.bell = false;
            }
            self.status = Status::Working;
        }
    }

    pub fn exit(&mut self, code: i32) {
        if !matches!(self.status, Status::Exited(_)) {
            self.status = Status::Exited(code);
        }
    }

    pub fn seen(&mut self) {
        if self.status == Status::Done {
            self.status = Status::Idle;
            self.bell = false;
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
        } else if matches!(self.status, Status::Working | Status::NeedsReply) {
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

    const MENU: &str = "Do you want to proceed?\n❯ 1. Yes\n  2. No\n";

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_silent_build_is_only_an_estimated_pause() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 2000);
        assert_eq!(t.origin(), Some(Origin::Output));
        t.tick(at(s, 4000), || "   Compiling enxame v0.1.0".into());
        assert_eq!(t.origin(), Some(Origin::Pause { bell: false }));
        // Voltou a escrever: a pausa era só um palpite.
        run(&mut t, s, 60_000, 61_500);
        assert_eq!(t.origin(), Some(Origin::Output));
    }

    #[test]
    fn a_lone_bell_changes_nothing() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        t.bell(s);
        t.output(s);
        t.tick(at(s, 2500), || "$ ".into());
        assert_eq!((t.status, t.origin()), (Status::Idle, None));
    }

    #[test]
    fn a_bell_is_a_detail_of_the_pause() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 2000);
        t.bell(at(s, 2000));
        t.bell(at(s, 2000));
        assert_eq!(t.status, Status::Working);
        t.tick(at(s, 4000), String::new);
        assert_eq!(t.origin(), Some(Origin::Pause { bell: true }));
        t.seen();
        run(&mut t, s, 5000, 7000);
        t.tick(at(s, 9000), String::new);
        assert_eq!(t.origin(), Some(Origin::Pause { bell: false }), "era do trabalho anterior");
    }

    #[test]
    fn a_bell_right_after_a_key_is_an_echo() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 2000);
        t.input(at(s, 2100));
        t.bell(at(s, 2110));
        run(&mut t, s, 2500, 4000);
        t.tick(at(s, 6000), String::new);
        assert_eq!(t.origin(), Some(Origin::Pause { bell: false }));
    }

    #[test]
    fn a_question_wins_over_the_bell_and_the_pause() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 2000);
        t.bell(at(s, 2000));
        t.tick(at(s, 4000), || MENU.into());
        assert_eq!(t.origin(), Some(Origin::Question));
        t.bell(at(s, 4100));
        t.seen();
        assert_eq!(t.origin(), Some(Origin::Question), "olhar não responde");
    }

    #[test]
    fn resizing_keeps_the_question_and_is_not_work() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 300);
        t.tick(at(s, 2500), || MENU.into());
        t.resized(at(s, 3000));
        t.output(at(s, 3050));
        t.tick(at(s, 3400), || MENU.into());
        t.tick(at(s, 5000), || MENU.into());
        assert_eq!(t.status, Status::NeedsReply);

        let mut t = Tracker::default();
        for i in 0..20 {
            t.resized(at(s, i * 100));
            t.output(at(s, i * 100 + 20));
        }
        t.tick(at(s, 5000), String::new);
        assert_eq!(t.status, Status::Idle);
    }

    #[test]
    fn an_answered_question_does_not_come_back() {
        let answered = "❯ 1. Yes\n  2. No\n✻ Pensando…\n● Pronto.\n> \n";
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 300);
        t.tick(at(s, 2500), || MENU.into());
        t.answered(at(s, 3000));
        assert_eq!(t.origin(), Some(Origin::Output));
        t.tick(at(s, 5000), || answered.into());
        assert_eq!(t.origin(), Some(Origin::Pause { bell: false }));

        // Sumiu da tela sem ninguém responder por aqui.
        let mut t = Tracker::default();
        run(&mut t, s, 0, 300);
        t.tick(at(s, 2500), || MENU.into());
        t.output(at(s, 3000));
        t.tick(at(s, 5000), || answered.into());
        assert_eq!(t.origin(), Some(Origin::Pause { bell: false }));
    }

    #[test]
    fn nothing_changes_after_the_exit() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 2000);
        t.exit(3);
        t.exit(0);
        t.answered(at(s, 2100));
        t.input(at(s, 2200));
        t.bell(at(s, 3000));
        run(&mut t, s, 3000, 5000);
        t.tick(at(s, 9000), || MENU.into());
        t.seen();
        assert_eq!(t.origin(), Some(Origin::Exit(3)));
        assert!(!t.pending());
    }

    /// O subagente escreve na mesma tela: o principal segue trabalhando até tudo calar.
    #[test]
    fn a_subagent_that_ends_does_not_end_the_session() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        let done = "● Task(revisar)\n  ⎿ Done (3 tool uses)\n✻ Pensando…";
        run(&mut t, s, 0, 2000);
        t.tick(at(s, 2400), || done.into());
        run(&mut t, s, 2500, 4000);
        t.tick(at(s, 4400), || done.into());
        assert_eq!(t.origin(), Some(Origin::Output));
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
