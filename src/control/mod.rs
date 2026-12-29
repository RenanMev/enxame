//! O que um terminal do Enxame pode pedir ao app: ver os vizinhos, mandar pedidos e abrir
//! outro agente. O CLI é só uma das portas: `mailbox::ask` serve a qualquer outra.

pub mod cli;
pub mod mailbox;
pub mod observe;
pub mod rules;

use serde::{Deserialize, Serialize};

/// A pasta de pedidos e o passe deste terminal.
pub const FOLDER_ENV: &str = "ENXAME_CONTROLE";
pub const PASS_ENV: &str = "ENXAME_PASSE";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    List,
    Read {
        terminal: i64,
        lines: usize,
    },
    Changes {
        terminal: i64,
    },
    Send {
        terminal: i64,
        text: String,
    },
    State {
        terminal: i64,
    },
    Open {
        agent: Option<String>,
        model: Option<String>,
        name: Option<String>,
        prompt: String,
    },
    Board,
    Card(CardAsk),
    Flows,
    /// Um fluxo do Enxame faz a tarefa do quadro.
    Run {
        number: i64,
        flow: Option<String>,
    },
    /// O trabalho daquela tarefa já está na branch de quem pediu.
    Joined {
        number: i64,
    },
}

/// O que um agente faz com as tarefas do quadro. Sem número, é a que está com ele.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardAsk {
    Show { number: Option<i64> },
    Take { number: i64 },
    Note { number: Option<i64>, text: String },
    Ready { note: Option<String> },
    Drop { note: Option<String> },
    Suggest { text: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Terminals(Vec<Neighbor>),
    Text {
        title: String,
        text: String,
    },
    Changes(Vec<Changed>),
    Queued {
        position: usize,
        paused: bool,
    },
    State(State),
    /// A pessoa ainda vai decidir; outra resposta vem depois desta.
    Pending,
    Opened {
        terminal: i64,
    },
    /// Um texto pronto para o agente ler.
    Said(String),
    Refused(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Neighbor {
    pub id: i64,
    pub title: String,
    pub agent: String,
    pub state: State,
    /// É o terminal que perguntou.
    pub own: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Changed {
    pub path: String,
    pub mark: String,
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Também enquanto há pedido na fila para sair.
    Working,
    Ready,
    Asking,
    /// Há pedidos, mas a fila só anda quando a pessoa mandar.
    Paused,
    Closed,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Working => "trabalhando",
            State::Ready => "livre",
            State::Asking => "precisa da pessoa",
            State::Paused => "fila pausada",
            State::Closed => "fechado",
        }
    }
}
