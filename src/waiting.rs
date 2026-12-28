//! Quem espera a pessoa, e quem vem primeiro. Só decide a ordem; quem junta a lista e abre
//! o terminal é a interface.

use std::collections::HashSet;

use crate::{flow::model::StepId, term::Event};

/// Onde a pessoa resolve o que está esperando.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Uma aba, pelo número do terminal dela.
    Tab { task: i64, tab: u64 },
    /// O quadro do fluxo, com esta etapa escolhida.
    Step { task: i64, step: StepId },
    /// O quadro do fluxo inteiro: pausado ou terminado.
    Flow { task: i64 },
}

impl Place {
    pub fn task(self) -> i64 {
        match self {
            Self::Tab { task, .. } | Self::Step { task, .. } | Self::Flow { task } => task,
        }
    }
}

/// Na ordem em que se atende.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// O agente não segue sem uma resposta.
    Question,
    Failure,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item {
    pub place: Place,
    pub kind: Kind,
    pub event: Event,
}

/// O que a pessoa já percorreu e o que deixou para depois. Vale para o evento, não para a
/// aba: um pedido novo no mesmo lugar volta a contar.
#[derive(Default)]
pub struct Turn {
    visited: HashSet<u64>,
    deferred: HashSet<u64>,
}

impl Turn {
    /// O próximo a atender. `items` vem na ordem da barra lateral, que desempata. O que está
    /// à frente nunca é escolhido: `None` diz que não há outro.
    pub fn next(&mut self, items: &[Item], front: Option<Place>) -> Option<Item> {
        let mut order: Vec<Item> =
            items.iter().filter(|i| !self.is_deferred(i.event)).copied().collect();
        order.sort_by_key(|i| (i.kind, i.event.since));
        let here = |i: &Item| Some(i.place) == front;
        self.visited.extend(order.iter().filter(|i| here(i)).map(|i| i.event.id));
        let fresh = |visited: &HashSet<u64>| {
            order.iter().find(|i| !here(i) && !visited.contains(&i.event.id)).copied()
        };
        let next = fresh(&self.visited).or_else(|| {
            // Todos vistos: começa outra volta.
            self.visited.clear();
            fresh(&self.visited)
        })?;
        self.visited.insert(next.event.id);
        Some(next)
    }

    /// Fora do salto até haver outro evento no mesmo lugar.
    pub fn defer(&mut self, event: Event) {
        self.deferred.insert(event.id);
    }

    pub fn is_deferred(&self, event: Event) -> bool {
        self.deferred.contains(&event.id)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// Cada item numa aba própria, esperando desde `since` segundos depois do começo.
    fn list(kinds: &[(Kind, u64)]) -> Vec<Item> {
        let start = Instant::now();
        let item = |(i, (kind, since)): (usize, &(Kind, u64))| Item {
            place: Place::Tab { task: i as i64, tab: i as u64 },
            kind: *kind,
            event: Event::new(start + Duration::from_secs(*since)),
        };
        kinds.iter().enumerate().map(item).collect()
    }

    /// Salta `n` vezes, sempre a partir de onde o salto anterior parou.
    fn walk(turn: &mut Turn, items: &[Item], front: &mut Option<Place>, n: usize) -> Vec<i64> {
        (0..n)
            .map(|_| {
                *front = turn.next(items, *front).map(|i| i.place);
                front.map_or(-1, Place::task)
            })
            .collect()
    }

    use Kind::*;

    #[test]
    fn a_question_comes_before_older_endings() {
        let items = list(&[(Ready, 0), (Ready, 1), (Question, 9)]);
        assert_eq!(walk(&mut Turn::default(), &items, &mut None, 4), [2, 0, 1, 2]);
    }

    #[test]
    fn the_jump_goes_through_all_before_repeating() {
        let items = list(&[(Ready, 5), (Failure, 4), (Question, 3), (Ready, 1), (Question, 2)]);
        let mut turn = Turn::default();
        assert_eq!(walk(&mut turn, &items, &mut None, 7), [4, 2, 1, 3, 0, 4, 2]);
    }

    #[test]
    fn endings_alone_still_take_turns() {
        let items = list(&[(Ready, 1), (Ready, 0)]);
        assert_eq!(walk(&mut Turn::default(), &items, &mut None, 4), [1, 0, 1, 0]);
    }

    #[test]
    fn what_is_in_front_is_not_chosen() {
        let items = list(&[(Question, 0), (Ready, 1)]);
        let mut turn = Turn::default();
        assert_eq!(turn.next(&items, Some(items[0].place)), Some(items[1]));
        assert_eq!(turn.next(&items[..1], Some(items[0].place)), None);
        // De outra tela, volta a ele mesmo já visto.
        assert_eq!(turn.next(&items[..1], None), Some(items[0]));
        assert_eq!(turn.next(&[], None), None);
    }

    #[test]
    fn a_new_question_cuts_in() {
        let mut items = list(&[(Question, 0), (Ready, 1), (Ready, 2)]);
        let (mut turn, mut front) = (Turn::default(), None);
        assert_eq!(walk(&mut turn, &items, &mut front, 2), [0, 1]);
        items[0].event = Event::new(Instant::now() + Duration::from_secs(60));
        assert_eq!(walk(&mut turn, &items, &mut front, 2), [0, 2]);
    }

    #[test]
    fn a_deferred_event_waits_for_a_new_one() {
        let mut items = list(&[(Question, 0), (Question, 1), (Ready, 2)]);
        let (mut turn, mut front) = (Turn::default(), None);
        turn.defer(items[0].event);
        assert_eq!(walk(&mut turn, &items, &mut front, 3), [1, 2, 1]);
        assert_eq!(turn.next(&items[..1], None), None);
        items[0].event = Event::new(items[0].event.since);
        assert_eq!(walk(&mut turn, &items, &mut front, 1), [0]);
    }

    #[test]
    fn ties_follow_the_sidebar() {
        let items = list(&[(Ready, 0), (Ready, 0), (Ready, 0)]);
        assert_eq!(walk(&mut Turn::default(), &items, &mut None, 6), [0, 1, 2, 0, 1, 2]);
    }
}
