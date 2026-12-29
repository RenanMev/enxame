//! Deduz o que o agente está fazendo só pelo comportamento do terminal, para
//! funcionar com qualquer CLI: escrevendo sem parar é trabalho; silêncio depois
//! disso é fim de vez, ou uma pergunta se a tela mostrar uma.

use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use super::question::{self, Key};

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
    /// O hook do agente disse que ele pede permissão.
    Permission,
    /// O hook do agente disse que o turno acabou. Não diz que o trabalho está certo.
    TurnEnd,
    /// O processo saiu.
    Exit(i32),
}

/// Algo que pede a pessoa: uma pergunta, um fim ou uma falha. O número não se repete em
/// nenhum terminal; o mesmo pedido redesenhado continua com o mesmo número.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub id: u64,
    pub since: Instant,
}

impl Event {
    pub fn new(since: Instant) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { id: NEXT.fetch_add(1, Ordering::Relaxed), since }
    }
}

/// A última pergunta vista.
#[derive(Debug)]
struct Asked {
    key: Key,
    event: Event,
    /// A pessoa mexeu no terminal depois dela: se sair da tela, foi respondida.
    touched: bool,
    gone: Option<Instant>,
}

/// Fora da tela por mais tempo que isto, a pergunta que volta é outra.
const BLINK: Duration = Duration::from_secs(10);
/// Quanto o programa pode levar para redesenhar depois de mudar o tamanho.
const REFLOW: Duration = Duration::from_secs(3);
const QUIET: Duration = Duration::from_millis(1800);
const WARMUP: Duration = Duration::from_millis(1000);
const ECHO: Duration = Duration::from_millis(350);
/// Escrevendo este tempo todo sem pergunta na tela, o pedido do agente já foi decidido por
/// outro hook ou pelo modo automático, sem menu.
const RELEASE: Duration = Duration::from_secs(4);

/// Um pedido de permissão que veio do hook.
#[derive(Debug)]
struct Wanted {
    event: Event,
    writing_since: Option<Instant>,
}

#[derive(Debug)]
pub struct Tracker {
    pub status: Status,
    burst_start: Option<Instant>,
    last_output: Option<Instant>,
    last_input: Option<Instant>,
    /// Desde quando a tela mostra uma pergunta sem ficar em silêncio.
    asking_since: Option<Instant>,
    /// Outra pergunta no lugar da anunciada; pode estar só passando.
    changing: Option<(Key, Instant)>,
    asked: Option<Asked>,
    /// O fim ou a saída ainda não vista.
    ended: Option<Event>,
    last_resize: Option<Instant>,
    /// A campainha tocou desde a última entrada. É só um detalhe da pausa.
    bell: bool,
    wanted: Option<Wanted>,
    /// O fim atual veio do hook, não de um silêncio.
    turn_ended: bool,
}

impl Default for Tracker {
    fn default() -> Self {
        Self {
            status: Status::Idle,
            burst_start: None,
            last_output: None,
            last_input: None,
            asking_since: None,
            changing: None,
            asked: None,
            ended: None,
            last_resize: None,
            bell: false,
            wanted: None,
            turn_ended: false,
        }
    }
}

impl Tracker {
    /// `None`: nada aconteceu desde a última vez que a pessoa olhou ou digitou.
    pub fn origin(&self) -> Option<Origin> {
        match self.status {
            Status::Idle => None,
            Status::Working => Some(Origin::Output),
            Status::NeedsReply if self.wanted.is_some() => Some(Origin::Permission),
            Status::NeedsReply => Some(Origin::Question),
            Status::Done if self.turn_ended => Some(Origin::TurnEnd),
            Status::Done => Some(Origin::Pause { bell: self.bell }),
            Status::Exited(code) => Some(Origin::Exit(code)),
        }
    }

    /// O que espera a pessoa agora. Uma falha já vista não espera mais.
    pub fn event(&self) -> Option<Event> {
        match self.status {
            Status::Idle | Status::Working => None,
            Status::NeedsReply => self.question(),
            Status::Done | Status::Exited(_) => self.ended,
        }
    }

    /// A pergunta que ainda pode estar na tela, mesmo que uma seta tenha mudado o estado.
    pub fn question(&self) -> Option<Event> {
        self.asked.as_ref().map(|a| a.event).or(self.wanted.as_ref().map(|w| w.event))
    }

    /// O hook avisou que o agente pede permissão. Com o menu já na tela, é o mesmo pedido.
    pub fn permission(&mut self, now: Instant) {
        if matches!(self.status, Status::Exited(_)) {
            return;
        }
        let on_screen = self.asked.as_ref().filter(|a| a.gone.is_none());
        let event = match on_screen.filter(|_| self.status == Status::NeedsReply) {
            Some(asked) => asked.event,
            None => {
                self.asked = None;
                Event::new(now)
            }
        };
        self.wanted = Some(Wanted { event, writing_since: None });
        self.status = Status::NeedsReply;
    }

    /// O hook avisou que o turno acabou. Uma pergunta que está na tela continua valendo.
    pub fn turn_end(&mut self, now: Instant) {
        let asking = self.status == Status::NeedsReply && self.wanted.is_none();
        if matches!(self.status, Status::Exited(_)) || asking {
            return;
        }
        self.wanted = None;
        self.asked = None;
        self.asking_since = None;
        self.burst_start = None;
        self.status = Status::Done;
        self.turn_ended = true;
        // O mesmo fim que uma pausa já tenha anunciado.
        self.ended.get_or_insert_with(|| Event::new(now));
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
        self.changing = None;
        self.bell = false;
        self.wanted = None;
        self.touched();
        if !matches!(self.status, Status::Exited(_)) {
            self.ended = None;
        }
        if matches!(self.status, Status::NeedsReply | Status::Done) {
            self.status = Status::Idle;
        }
    }

    /// A pessoa mexeu no terminal. Também vale para o mouse, que não muda o estado.
    pub fn touched(&mut self) {
        if let Some(asked) = &mut self.asked {
            asked.touched = true;
        }
    }

    /// Mudar o tamanho só redesenha: uma pergunta aberta continua aberta.
    pub fn resized(&mut self, now: Instant) {
        self.last_input = Some(now);
        self.last_resize = Some(now);
    }

    /// Pergunta respondida pelo app: o agente volta ao trabalho; o silêncio
    /// seguinte decide se terminou ou se perguntou outra vez.
    pub fn answered(&mut self, now: Instant) {
        // A resposta pode chegar depois de o programa sair.
        if matches!(self.status, Status::Exited(_)) {
            return;
        }
        self.input(now);
        self.asked = None;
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
            self.turn_ended = false;
        }
    }

    pub fn exit(&mut self, code: i32, now: Instant) {
        if !matches!(self.status, Status::Exited(_)) {
            self.status = Status::Exited(code);
            self.asked = None;
            self.wanted = None;
            self.ended = (code != 0).then(|| Event::new(now));
        }
    }

    pub fn seen(&mut self) {
        if self.status != Status::NeedsReply {
            self.ended = None;
        }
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
            let screen = screen();
            if let Some(wanted) = &mut self.wanted {
                if asks_for_reply(&screen) {
                    wanted.writing_since = None;
                } else if now - *wanted.writing_since.get_or_insert(now) >= RELEASE {
                    self.wanted = None;
                    self.gone(now);
                    self.status = Status::Working;
                    self.turn_ended = false;
                    return;
                }
            }
            let Some(key) = question::read(&screen).map(|q| q.key()) else {
                if self.wanted.is_some() {
                    return;
                }
                self.asking_since = None;
                self.gone(now);
                if self.status == Status::NeedsReply {
                    self.status = Status::Working;
                }
                return;
            };
            let since = *self.asking_since.get_or_insert(now);
            if self.status == Status::NeedsReply && self.asked.is_none() {
                // O menu do pedido que o hook já anunciou.
                self.ask(key, now);
            } else if self.status != Status::NeedsReply {
                if now - since >= QUIET {
                    self.status = Status::NeedsReply;
                    self.ask(key, now);
                }
            } else if self.is_same(key, now) {
                self.ask(key, now);
            } else {
                // Meio desenhada, ela parece outra: só vale a que parar quieta.
                let since = self.changing.filter(|(k, _)| *k == key).map_or(now, |(_, t)| t);
                self.changing = Some((key, since));
                if now - since >= QUIET {
                    self.ask(key, now);
                }
            }
            return;
        }
        self.asking_since = None;
        self.last_output = None;
        self.burst_start = None;
        let screen = screen();
        if let Some(wanted) = &mut self.wanted {
            // O silêncio não desfaz o pedido: o menu pode não ser dos que o app reconhece.
            wanted.writing_since = None;
            if !asks_for_reply(&screen) {
                return;
            }
        }
        if asks_for_reply(&screen) {
            let key =
                question::read(&screen).map_or_else(|| question::loose_key(&screen), |q| q.key());
            self.status = Status::NeedsReply;
            self.ask(key, now);
            return;
        }
        self.gone(now);
        if matches!(self.status, Status::Working | Status::NeedsReply) {
            self.status = Status::Done;
            // Parar, voltar a escrever e parar outra vez é um fim só.
            self.ended.get_or_insert_with(|| Event::new(now));
        }
    }

    fn is_same(&self, key: Key, now: Instant) -> bool {
        self.asked.as_ref().is_some_and(|a| {
            let resized = self.last_resize.is_some_and(|t| now - t < REFLOW);
            let back = a.gone.is_none_or(|t| now - t < BLINK);
            back && (a.key == key || resized && !a.touched && a.key.ending == key.ending)
        })
    }

    fn ask(&mut self, key: Key, now: Instant) {
        self.changing = None;
        let same = self.is_same(key, now);
        match &mut self.asked {
            Some(asked) if same => (asked.key, asked.gone) = (key, None),
            _ => {
                // O menu que aparece depois do hook não é um pedido novo.
                let unseen = self.wanted.as_ref().filter(|_| self.asked.is_none());
                let event = unseen.map_or_else(|| Event::new(now), |w| w.event);
                self.asked = Some(Asked { key, event, touched: false, gone: None });
            }
        }
    }

    /// Não há pergunta na tela.
    fn gone(&mut self, now: Instant) {
        self.changing = None;
        if let Some(asked) = &mut self.asked {
            asked.gone.get_or_insert(now);
        }
        if self.asked.as_ref().is_some_and(|a| a.touched) {
            self.asked = None;
        }
    }
}

/// Reconhece menus de aprovação e perguntas de sim ou não no fim da tela. Uma
/// pergunta já respondida continua visível mais acima e não conta.
pub fn asks_for_reply(screen: &str) -> bool {
    // O que ganha botões também não pode receber um Enter por engano.
    if question::read(screen).is_some() {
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

    /// Escreve e olha a tela de 400 em 400 ms, como no app.
    fn blink(t: &mut Tracker, start: Instant, from: u64, to: u64, screen: &str) {
        for ms in (from..to).step_by(400) {
            t.output(at(start, ms));
            t.tick(at(start, ms + 100), || screen.into());
        }
    }

    /// Escreve uma vez e se cala.
    fn draw(t: &mut Tracker, start: Instant, ms: u64, screen: &str) -> Option<u64> {
        t.output(at(start, ms));
        t.tick(at(start, ms + 100), || screen.into());
        t.tick(at(start, ms + 2000), || screen.into());
        t.event().map(|e| e.id)
    }

    #[test]
    fn three_redraws_are_one_event() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        let first = draw(&mut t, s, 0, MENU);
        let since = t.event().unwrap().since;
        for i in 1..4 {
            blink(&mut t, s, i * 5000, i * 5000 + 400, "");
            assert_eq!(t.status, Status::Working, "sumiu por um instante");
            assert_eq!(draw(&mut t, s, i * 5000 + 500, MENU), first);
        }
        assert_eq!(t.event().unwrap().since, since);
        // Longe da tela por muito tempo, já é outro pedido.
        blink(&mut t, s, 30_000, 45_000, "● Rodando");
        assert_ne!(draw(&mut t, s, 46_000, MENU), first);
    }

    #[test]
    fn another_question_in_the_same_place_is_another_event() {
        let other = MENU.replace("proceed", "delete");
        let (mut t, s) = (Tracker::default(), Instant::now());
        let first = draw(&mut t, s, 0, MENU).unwrap();
        let second = draw(&mut t, s, 5000, &other).unwrap();
        assert!(second > first);
        // Com a tela piscando, só depois de ela parar quieta.
        blink(&mut t, s, 10_000, 11_000, MENU);
        assert_eq!(t.event().unwrap().id, second);
        blink(&mut t, s, 11_000, 13_000, MENU);
        assert!(t.event().unwrap().id > second);
    }

    #[test]
    fn only_a_reply_makes_the_same_question_new() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        let first = draw(&mut t, s, 0, MENU);
        // Mais estreita, a pergunta quebra em duas linhas.
        t.resized(at(s, 2500));
        assert_eq!(draw(&mut t, s, 2510, "Do you want to\nproceed?\n❯ 1. Yes\n  2. No\n"), first);
        // Outra pergunta com as mesmas respostas não se confunde com a que quebrou.
        let mut other = Tracker::default();
        let id = draw(&mut other, s, 0, MENU);
        other.resized(at(s, 2500));
        assert_ne!(draw(&mut other, s, 2510, &MENU.replace("proceed", "delete")), id);
        // As setas mexem no menu, mas ele continua aberto.
        let moved = MENU.replace("❯ 1.", "  1.").replace("  2.", "❯ 2.");
        t.input(at(s, 6000));
        assert_eq!(t.question().map(|e| e.id), first);
        assert_eq!(draw(&mut t, s, 6010, &moved), first);
        // Respondida no terminal, e perguntada outra vez.
        t.input(at(s, 9000));
        blink(&mut t, s, 9010, 9400, "● Rodando");
        let second = draw(&mut t, s, 9500, MENU);
        assert_ne!(second, first);
        // Respondida pelo app.
        t.answered(at(s, 12_000));
        assert_eq!(t.event(), None);
        assert_ne!(draw(&mut t, s, 12_500, MENU), second);
    }

    #[test]
    fn a_pause_that_resumes_alone_is_one_event() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        let turn = |t: &mut Tracker, from: u64| {
            run(t, s, from, from + 2000);
            t.tick(at(s, from + 4000), String::new);
            assert_eq!(t.status, Status::Done);
            t.event().unwrap().id
        };
        let first = turn(&mut t, 0);
        assert_eq!(turn(&mut t, 5000), first);
        t.input(at(s, 9500));
        let second = turn(&mut t, 10_000);
        assert_ne!(second, first);
        t.seen();
        assert_eq!(t.event(), None);
        assert_ne!(turn(&mut t, 15_000), second);
    }

    #[test]
    fn a_failure_waits_until_seen() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        t.exit(2, s);
        assert!(t.event().is_some());
        t.seen();
        assert_eq!((t.status, t.event()), (Status::Exited(2), None));
        let mut t = Tracker::default();
        t.exit(0, s);
        assert_eq!(t.event(), None);
    }

    #[test]
    fn nothing_changes_after_the_exit() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 2000);
        t.exit(3, at(s, 2050));
        t.exit(0, at(s, 2060));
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
    fn a_permission_from_the_agent_outlasts_the_estimated_pause() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 2000);
        t.permission(at(s, 2100));
        let id = t.event().unwrap().id;
        t.tick(at(s, 4500), || "um menu que o app não conhece".into());
        t.tick(at(s, 9000), String::new);
        assert_eq!((t.status, t.origin()), (Status::NeedsReply, Some(Origin::Permission)));
        t.seen();
        assert_eq!(t.event().map(|e| e.id), Some(id), "olhar não responde");
        t.input(at(s, 9500));
        assert_eq!((t.status, t.origin()), (Status::Idle, None));
    }

    #[test]
    fn the_menu_and_the_hook_are_one_event() {
        for hook_first in [true, false] {
            let (mut t, s) = (Tracker::default(), Instant::now());
            run(&mut t, s, 0, 2000);
            let id = if hook_first {
                t.permission(at(s, 2100));
                let id = t.event().unwrap().id;
                draw(&mut t, s, 2200, MENU);
                id
            } else {
                let id = draw(&mut t, s, 2200, MENU).unwrap();
                t.permission(at(s, 4300));
                id
            };
            assert_eq!(t.event().unwrap().id, id, "{hook_first}");
            blink(&mut t, s, 5000, 12_000, MENU);
            assert_eq!((t.event().unwrap().id, t.origin()), (id, Some(Origin::Permission)));
        }
    }

    #[test]
    fn a_permission_decided_without_the_person_is_released_by_the_output() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 2000);
        t.permission(at(s, 2100));
        blink(&mut t, s, 2200, 5000, "● Rodando");
        assert_eq!(t.status, Status::NeedsReply, "pode ainda estar desenhando o menu");
        blink(&mut t, s, 5000, 8000, "● Rodando");
        assert_eq!((t.status, t.origin()), (Status::Working, Some(Origin::Output)));
        assert_eq!(t.question(), None);
    }

    #[test]
    fn the_agent_ends_the_turn_once() {
        let (mut t, s) = (Tracker::default(), Instant::now());
        run(&mut t, s, 0, 2000);
        t.permission(at(s, 2100));
        t.turn_end(at(s, 2500));
        assert_eq!(t.origin(), Some(Origin::TurnEnd));
        let id = t.event().unwrap().id;
        t.tick(at(s, 5000), String::new);
        assert_eq!((t.origin(), t.event().unwrap().id), (Some(Origin::TurnEnd), id));
        // Voltou a escrever: o que vier depois já é de novo um palpite.
        run(&mut t, s, 6000, 8000);
        t.tick(at(s, 10_000), String::new);
        assert_eq!(t.origin(), Some(Origin::Pause { bell: false }));
        // A pausa estimada antes do aviso é o mesmo fim.
        let before = t.event().unwrap().id;
        t.turn_end(at(s, 10_100));
        assert_eq!((t.origin(), t.event().unwrap().id), (Some(Origin::TurnEnd), before));

        // Nada disto mexe num processo que saiu, nem esconde um menu aberto.
        let mut t = Tracker::default();
        draw(&mut t, s, 0, MENU);
        t.turn_end(at(s, 2500));
        assert_eq!(t.origin(), Some(Origin::Question));
        t.exit(1, at(s, 3000));
        t.permission(at(s, 3100));
        t.turn_end(at(s, 3200));
        assert_eq!(t.origin(), Some(Origin::Exit(1)));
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
