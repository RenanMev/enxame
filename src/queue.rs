//! Fila de pedidos de um agente: quando entregar o próximo. Só decide; quem
//! entrega é a interface, e o relógio vem de fora.

use std::time::{Duration, Instant};

use crate::term::{Delivery, Status};

/// Um agente recém-aberto ainda está carregando.
const STARTUP: Duration = Duration::from_secs(8);
/// Silêncio mínimo antes de falar: uma pausa curta não é o fim da vez.
const QUIET: Duration = Duration::from_secs(3);
/// Resposta tão curta que o agente nem chegou a contar como trabalhando.
const NO_SIGNAL: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: i64,
    pub text: String,
}

/// O que se sabe do agente agora.
#[derive(Clone, Copy, Debug)]
pub struct Signals {
    /// `None`: não há agente aberto.
    pub status: Option<Status>,
    pub quiet: Duration,
    pub open_for: Duration,
}

#[derive(Debug, PartialEq)]
pub enum Next {
    Nothing,
    /// Vale olhar de novo daqui a tanto, mesmo sem mudança de estado.
    Wait(Duration),
    Send(Request),
}

#[derive(Debug, Default)]
pub struct Queue {
    pub items: Vec<Request>,
    pub paused: bool,
    /// Por que a última tentativa não saiu.
    pub refusal: Option<Delivery>,
    /// Sendo editado: não sai enquanto a pessoa mexe nele.
    pub held: Option<i64>,
    /// Quando saiu o último, e se o agente já foi visto trabalhando depois.
    in_flight: Option<(Instant, bool)>,
}

impl Queue {
    pub fn step(&mut self, now: Instant, s: Signals) -> Next {
        if s.status == Some(Status::Working) {
            // A recusa anterior já não vale: a pergunta foi respondida ou o texto, enviado.
            self.refusal = None;
            if let Some((_, worked)) = &mut self.in_flight {
                *worked = true;
            }
        }
        if self.items.is_empty() {
            return Next::Nothing;
        }
        match s.status {
            // Quem reabre o agente não espera ver pedidos saindo sozinhos.
            None | Some(Status::Exited(_)) => {
                self.paused = true;
                self.in_flight = None;
                return Next::Nothing;
            }
            Some(Status::Working | Status::NeedsReply) => return Next::Nothing,
            Some(Status::Idle | Status::Done) => {}
        }
        if self.paused {
            return Next::Nothing;
        }
        let mut left = STARTUP.saturating_sub(s.open_for).max(QUIET.saturating_sub(s.quiet));
        if let Some((when, false)) = self.in_flight {
            left = left.max(NO_SIGNAL.saturating_sub(now.saturating_duration_since(when)));
        }
        if !left.is_zero() {
            return Next::Wait(left);
        }
        match self.items.first() {
            Some(p) if self.held != Some(p.id) => Next::Send(p.clone()),
            _ => Next::Nothing,
        }
    }

    /// Nada espera para sair, e o último que saiu já foi visto em andamento.
    pub fn settled(&self, now: Instant) -> bool {
        let starting = matches!(self.in_flight, Some((when, false))
            if now.saturating_duration_since(when) < NO_SIGNAL);
        self.items.is_empty() && !starting
    }

    /// Só sai da fila o que foi de fato enviado; recusado continua no lugar.
    pub fn result(&mut self, id: i64, r: Delivery, now: Instant) {
        if r == Delivery::Sent {
            self.remove(id);
            self.in_flight = Some((now, false));
            self.refusal = None;
        } else {
            self.refusal = Some(r);
        }
    }

    pub fn remove(&mut self, id: i64) {
        self.items.retain(|p| p.id != id);
        if self.held == Some(id) {
            self.held = None;
        }
        if self.items.is_empty() {
            self.paused = false;
            self.refusal = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    fn s(status: Status) -> Signals {
        Signals { status: Some(status), quiet: LONG, open_for: LONG }
    }

    fn queue(n: i64) -> Queue {
        let items = (1..=n).map(|id| Request { id, text: format!("p{id}") }).collect();
        Queue { items, ..Default::default() }
    }

    fn sends(f: &mut Queue, now: Instant, signals: Signals) -> i64 {
        match f.step(now, signals) {
            Next::Send(p) => p.id,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn one_at_a_time_after_each_turn() {
        let (mut f, t) = (queue(2), Instant::now());
        assert_eq!(f.step(t, s(Status::Working)), Next::Nothing);
        assert_eq!(sends(&mut f, t, s(Status::Done)), 1);
        f.result(1, Delivery::Sent, t);
        // Logo depois o agente ainda parece parado: o segundo não pode sair junto.
        assert!(matches!(f.step(t, s(Status::Idle)), Next::Wait(_)));
        assert_eq!(f.step(t, s(Status::Working)), Next::Nothing);
        assert_eq!(sends(&mut f, t, s(Status::Done)), 2);
    }

    #[test]
    fn quick_answer_does_not_stall_the_queue() {
        let (mut f, t) = (queue(2), Instant::now());
        f.result(1, Delivery::Sent, t);
        let after = t + NO_SIGNAL;
        assert_eq!(sends(&mut f, after, s(Status::Idle)), 2);
    }

    #[test]
    fn refused_is_kept_once() {
        let (mut f, t) = (queue(1), Instant::now());
        for r in [Delivery::Asking, Delivery::Draft] {
            assert_eq!(sends(&mut f, t, s(Status::Done)), 1);
            f.result(1, r, t);
            assert_eq!((f.items.len(), f.refusal), (1, Some(r)));
        }
        assert_eq!(f.step(t, s(Status::NeedsReply)), Next::Nothing);
        assert_eq!(sends(&mut f, t, s(Status::Idle)), 1);
        f.result(1, Delivery::Sent, t);
        assert_eq!(f.step(t, s(Status::Done)), Next::Nothing);
    }

    #[test]
    fn waits_for_loading_and_quiet() {
        let (mut f, t) = (queue(1), Instant::now());
        let new = Signals { open_for: Duration::from_secs(2), ..s(Status::Idle) };
        assert_eq!(f.step(t, new), Next::Wait(Duration::from_secs(6)));
        let talking = Signals { quiet: Duration::from_secs(2), ..s(Status::Done) };
        assert_eq!(f.step(t, talking), Next::Wait(Duration::from_secs(1)));
    }

    #[test]
    fn closed_agent_pauses() {
        let t = Instant::now();
        for status in [None, Some(Status::Exited(0))] {
            let mut f = queue(1);
            assert_eq!(f.step(t, Signals { status, ..s(Status::Idle) }), Next::Nothing);
            assert!(f.paused);
            assert_eq!(f.step(t, s(Status::Done)), Next::Nothing, "reaberto continua pausada");
            f.paused = false;
            assert_eq!(sends(&mut f, t, s(Status::Done)), 1);
        }
    }

    #[test]
    fn edited_request_is_held() {
        let (mut f, t) = (queue(2), Instant::now());
        f.held = Some(1);
        assert_eq!(f.step(t, s(Status::Done)), Next::Nothing);
        f.remove(1);
        assert_eq!(sends(&mut f, t, s(Status::Done)), 2);
    }
}
