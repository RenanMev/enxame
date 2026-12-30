//! Agentes que a pessoa abriu à mão num terminal comum: descobertos pelo programa em
//! primeiro plano. Só mudam o que aparece; a fila continua fechada para eles, porque um
//! pedido que chegasse depois de o agente sair viraria comando no shell.

use std::{collections::HashMap, time::Duration};

use gpui::{Context, EntityId, SharedString};

use super::workspace::*;
use crate::{harness, store::Task};

const LOOK: Duration = Duration::from_secs(1);

/// O agente aberto em cada aba.
pub type Guests = HashMap<EntityId, String>;

impl Workspace {
    pub fn watch_guests(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(LOOK).await;
            let alive = this.update(cx, |this, cx| {
                let found = this.find_guests(cx);
                if found != this.guests {
                    this.guests = found;
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
    }

    fn find_guests(&self, cx: &Context<Self>) -> Guests {
        let mut found = Guests::new();
        for (task, set) in &self.terminals {
            let plain = self.task(*task).is_some_and(|t| t.harness == harness::TERMINAL);
            for tab in set.tabs.iter().filter(|t| t.step.is_none() && (plain || !t.agent)) {
                let args = tab.view.read(cx).foreground();
                if let Some(h) = args.and_then(|a| harness::running(&a, &self.harnesses)) {
                    found.insert(tab.view.entity_id(), h.id.clone());
                }
            }
        }
        found
    }

    /// O agente que o terminal mostra: o escolhido ao criar ou, num comum, o aberto à mão.
    pub fn shown_harness(&self, task: &Task) -> String {
        let guest = || {
            let set = self.terminals.get(&task.id)?;
            set.tabs.iter().find_map(|t| self.guests.get(&t.view.entity_id())).cloned()
        };
        Some(())
            .filter(|_| task.harness == harness::TERMINAL)
            .and_then(|_| guest())
            .unwrap_or_else(|| task.harness.clone())
    }

    /// O agente de uma aba; `None` num shell sem agente.
    pub fn tab_harness(&self, task: &Task, tab: &Tab) -> Option<String> {
        let guest = self.guests.get(&tab.view.entity_id()).cloned();
        guest.or_else(|| tab.agent.then(|| task.harness.clone()))
    }

    pub fn tab_name(&self, task: &Task, tab: &Tab) -> SharedString {
        match self.tab_harness(task, tab) {
            Some(id) => self.harness(&id).name.into(),
            None => tab.label.clone(),
        }
    }
}
