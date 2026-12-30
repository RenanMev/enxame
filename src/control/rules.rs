//! O que um agente pode fazer com os outros. Só decide; quem faz é a interface.

use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

use super::State;
use crate::{queue::Queue, term::Status, text::clean};

/// Dois agentes respondendo um ao outro nunca parariam sozinhos.
const PER_HOUR: usize = 30;
const HOUR: Duration = Duration::from_secs(3600);
const MAX_WAITING: usize = 10;
pub const MAX_OPENED: usize = 3;
pub const MAX_TEXT: usize = 20_000;
/// Um agente recém-aberto ainda não começou a escrever.
const STARTUP: Duration = Duration::from_secs(8);

#[derive(Default)]
pub struct Sent(HashMap<i64, VecDeque<Instant>>);

impl Sent {
    pub fn check(&mut self, from: i64, waiting: usize, now: Instant) -> Result<(), String> {
        let times = self.0.entry(from).or_default();
        times.retain(|t| now.saturating_duration_since(*t) < HOUR);
        if times.len() >= PER_HOUR {
            return Err(format!("Este terminal já mandou {PER_HOUR} pedidos na última hora."));
        }
        if waiting >= MAX_WAITING {
            return Err(format!("A fila daquele terminal já tem {waiting} pedidos."));
        }
        Ok(())
    }

    pub fn count(&mut self, from: i64, now: Instant) {
        self.0.entry(from).or_default().push_back(now);
    }
}

/// Tira o que não é texto e confere o tamanho.
pub fn check_text(text: &str) -> Result<String, String> {
    let text = clean(text).trim().to_string();
    match text.chars().count() {
        0 => Err("Falta o texto do pedido.".into()),
        n if n > MAX_TEXT => Err(format!("O pedido passa de {MAX_TEXT} caracteres.")),
        _ => Ok(text),
    }
}

const SIGNATURE: &str = "[Pedido do terminal ";

/// Se o texto veio de outro terminal. Vale para a fila gravada, que só guarda o texto.
pub fn is_signed(text: &str) -> bool {
    text.starts_with(SIGNATURE)
}

/// Diz de onde o pedido veio. Na frente, também impede que o texto vire um comando do
/// agente, como `/clear`.
pub fn sign(title: &str, id: i64, text: &str) -> String {
    format!("{SIGNATURE}{id}, “{}”, pelo Enxame. Não foi a pessoa.]\n{text}", line(title))
}

pub fn line(text: &str) -> String {
    clean(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn state(
    status: Option<Status>,
    queue: Option<&Queue>,
    open_for: Option<Duration>,
    now: Instant,
) -> State {
    match status {
        None | Some(Status::Exited(_)) => State::Closed,
        Some(Status::NeedsReply) => State::Asking,
        Some(Status::Working) => State::Working,
        Some(Status::Idle | Status::Done) => {
            let stuck = |q: &Queue| q.paused || q.refusal.is_some();
            if queue.is_some_and(|q| !q.items.is_empty() && stuck(q)) {
                State::Paused
            } else if queue.is_some_and(|q| !q.settled(now))
                || open_for.is_some_and(|t| t < STARTUP)
            {
                State::Working
            } else {
                State::Ready
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{queue::Request, term::Delivery};

    #[test]
    fn a_conversation_between_agents_has_an_end() {
        let (mut sent, now) = (Sent::default(), Instant::now());
        for _ in 0..PER_HOUR {
            sent.check(1, 0, now).unwrap();
            sent.count(1, now);
        }
        assert!(sent.check(1, 0, now).is_err());
        assert!(sent.check(2, 0, now).is_ok(), "o limite é de cada terminal");
        assert!(sent.check(2, MAX_WAITING, now).is_err());
        assert!(sent.check(1, 0, now + HOUR).is_ok());
    }

    #[test]
    fn a_request_says_who_sent_it_and_cannot_be_a_command() {
        let text = sign("Lo\ngin\x1b", 3, &check_text(" /clear\x1b[201~ ").unwrap());
        assert_eq!(
            text,
            "[Pedido do terminal 3, “Lo gin”, pelo Enxame. Não foi a pessoa.]\n/clear[201~"
        );
        assert!(is_signed(&text) && !is_signed("/clear"));
        assert!(check_text(" \x1b ").is_err());
        assert!(check_text(&"a".repeat(MAX_TEXT + 1)).is_err());
    }

    #[test]
    fn free_only_after_the_queued_request_is_really_done() {
        let now = Instant::now();
        let late = Some(Duration::from_secs(60));
        let is = |s, q: &Queue, open| state(Some(s), Some(q), open, now);
        let mut q = Queue::default();
        assert_eq!(is(Status::Done, &q, late), State::Ready);
        assert_eq!(is(Status::Idle, &q, Some(Duration::from_secs(1))), State::Working);
        q.items.push(Request { id: 1, text: "a".into() });
        assert_eq!(is(Status::Idle, &q, late), State::Working);
        q.paused = true;
        assert_eq!(is(Status::Idle, &q, late), State::Paused);
        q.paused = false;
        q.result(1, Delivery::Draft, now);
        assert_eq!(is(Status::Idle, &q, late), State::Paused, "há um rascunho no caminho");
        // Saiu da fila, mas o agente ainda não começou.
        q.result(1, Delivery::Sent, now);
        assert_eq!(is(Status::Idle, &q, late), State::Working);
        assert_eq!(is(Status::NeedsReply, &q, late), State::Asking);
        assert_eq!(state(None, None, None, now), State::Closed);
    }
}
