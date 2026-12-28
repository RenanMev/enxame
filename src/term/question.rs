//! Lê a pergunta que um agente deixou na tela, para responder sem abrir o terminal.
//! Na dúvida não lê nada: um botão errado aprovaria algo pela pessoa.

use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// Uma tecla só: o menu escolhe no toque.
    Key(&'static str),
    /// Texto seguido de Enter, para perguntas lidas por linha.
    Line(&'static str),
    /// Menu sem número: a posição da opção, alcançada com as setas.
    Arrows(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    /// Com a continuação e a descrição, para a dica.
    pub full: String,
    pub reply: Reply,
}

#[derive(Clone, Debug)]
pub struct Question {
    pub text: String,
    /// O comando ou o arquivo de que se trata.
    pub detail: Option<String>,
    /// Tudo que acompanha a pergunta: duas permissões com o mesmo texto diferem aqui.
    context: String,
    /// Vazio quando não há como responder com segurança.
    pub choices: Vec<Choice>,
    /// Posição marcada num menu de setas. Mudar de opção não muda a pergunta.
    pub marked: usize,
}

impl PartialEq for Question {
    fn eq(&self, o: &Self) -> bool {
        self.text == o.text && self.context == o.context && self.choices == o.choices
    }
}

/// Distingue uma pergunta da outra sem guardar o que estava na tela.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    whole: u64,
    /// A última palavra e as respostas: o que não muda quando a tela estreita e a pergunta
    /// quebra em outro lugar.
    pub ending: u64,
}

impl Question {
    pub fn key(&self) -> Key {
        // Num menu numerado a pergunta já está no contexto.
        let text = Some(&self.text).filter(|t| !self.context.lines().any(|l| l == *t));
        let context = self.context.lines().chain(text.map(String::as_str)).filter_map(steady);
        let replies = self.choices.iter().map(|c| c.full.clone());
        let last = self.text.split_whitespace().last().map(String::from);
        Key {
            whole: digest(context.chain(replies.clone())),
            ending: digest(last.into_iter().chain(replies)),
        }
    }
}

/// A chave de uma pergunta que `read` não entende: o fim da tela, sem a marca de seleção.
pub fn loose_key(screen: &str) -> Key {
    let lines: Vec<_> = screen
        .lines()
        .rev()
        .map(Line::new)
        .filter(|l| !l.empty() && !l.border && !footer(&l.s))
        .filter_map(|l| steady(l.s.trim_start().trim_start_matches(['❯', '›', '▶', '>', '→'])))
        .take(8)
        .collect();
    Key { whole: digest(lines), ending: 0 }
}

/// Espaços não contam: uma linha que quebra em outro lugar continua a mesma.
fn digest(lines: impl IntoIterator<Item = String>) -> u64 {
    let mut hash = DefaultHasher::new();
    for line in lines {
        line.chars().filter(|c| !c.is_whitespace()).for_each(|c| c.hash(&mut hash));
    }
    hash.finish()
}

/// A linha sem o que muda sozinho: sinais que piscam e contadores de tempo. `None` quando
/// ela é só a animação de quem trabalha.
fn steady(line: &str) -> Option<String> {
    let line = line.trim();
    let spins = |c: char| "✢✳✶✻✽".contains(c) || ('\u{2800}'..='\u{28ff}').contains(&c);
    let moving = line.starts_with(spins)
        || line.starts_with(['·', '*']) && line.contains('…')
        || line.to_lowercase().contains("to interrupt");
    if moving {
        return None;
    }
    let line = line.trim_start_matches(['●', '○', '⏺', '•']).trim_start();
    // “Rodando… (12s)”. Num comando o número faz parte do que se pergunta.
    let cut = line.rfind('…').filter(|_| !line.starts_with("$ ")).filter(|at| {
        let rest = line[at + '…'.len_utf8()..].trim_start().trim_start_matches('(');
        let unit = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        unit.len() < rest.len() && unit.starts_with(['s', 'm', 'h'])
    });
    Some(cut.map_or(line, |at| &line[..at]).to_string())
}

struct Line {
    /// Sem a moldura lateral, com o recuo preservado.
    s: String,
    framed: bool,
    /// Só traços de caixa.
    border: bool,
}

impl Line {
    fn new(raw: &str) -> Self {
        let t = raw.trim_end();
        let start = t.trim_start();
        let border = !start.is_empty()
            && start.chars().all(|c| c.is_whitespace() || ('\u{2500}'..='\u{259f}').contains(&c));
        match start.strip_prefix(['│', '┃', '|']).filter(|_| !border) {
            Some(rest) => {
                let rest = rest.trim_end().trim_end_matches(['│', '┃', '|']).trim_end();
                Self { s: rest.into(), framed: true, border }
            }
            None => Self { s: t.into(), framed: false, border },
        }
    }
    fn empty(&self) -> bool {
        self.s.trim().is_empty()
    }
    /// Linha contínua ou topo de caixa: separa o diálogo do que veio antes.
    fn separates(&self) -> bool {
        self.border && self.s.contains(['─', '━', '╭', '┌'])
    }
    fn indent(&self) -> usize {
        self.s.chars().take_while(|c| c.is_whitespace()).count()
    }
}

struct Numbered<'a> {
    col: usize,
    marked: bool,
    n: usize,
    label: &'a str,
}

fn numbered(l: &Line) -> Option<Numbered<'_>> {
    let mut rest = l.s.trim_start();
    let mut col = l.indent();
    let mut marked = false;
    if let Some(c) = rest.chars().next().filter(|c| "❯›>▶→●".contains(*c)) {
        // O Gemini marca com ●, que também abre parágrafos: só vale dentro da caixa.
        if c == '●' && !l.framed {
            return None;
        }
        let after = &rest[c.len_utf8()..];
        let clean = after.trim_start();
        col += 1 + after.chars().count() - clean.chars().count();
        rest = clean;
        marked = true;
    }
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let n = rest[..digits].parse().ok()?;
    let label = rest[digits..].strip_prefix(['.', ')'])?.strip_prefix(' ')?.trim();
    (!label.is_empty()).then_some(Numbered { col, marked, n, label })
}

/// Rodapé de menu. “esc to interrupt” é de quem está trabalhando, não perguntando.
fn footer(s: &str) -> bool {
    let s = s.to_lowercase();
    if s.contains("interrupt") {
        return false;
    }
    [
        "enter to",
        "press enter",
        "↑",
        "↓",
        "tab to amend",
        "to select",
        "to confirm",
        "to cancel",
        "waiting for",
        "arrow keys",
    ]
    .iter()
    .any(|p| s.contains(p))
        || s.split(|c: char| !c.is_alphanumeric()).any(|w| w == "esc")
}

/// Tira o atalho entre parênteses do fim: “Yes (y)” vira “Yes”.
fn without_shortcut(s: &str) -> String {
    match s.strip_suffix(')').and_then(|t| t.rsplit_once(" (")) {
        Some((name, key)) if key.len() <= 10 && !key.contains(' ') => name.into(),
        _ => s.into(),
    }
}

pub fn read(screen: &str) -> Option<Question> {
    let lines: Vec<Line> = screen.lines().map(Line::new).collect();
    yes_no_question(&lines).or_else(|| numbered_menu(&lines)).or_else(|| arrow_list(&lines))
}

/// A última linha que parece pergunta, quando não dá para montar as opções.
pub fn summary(screen: &str) -> Option<String> {
    screen
        .lines()
        .rev()
        .take(30)
        .map(Line::new)
        .map(|l| l.s.trim().to_string())
        .find(|s| s.ends_with('?') && s.chars().count() > 3)
}

/// O contexto acima de `until`: até a linha que separa o diálogo, ou um limite curto.
fn context(lines: &[Line], until: usize) -> (Vec<String>, bool) {
    let mut out = vec![];
    let mut bounded = false;
    for l in lines[..until].iter().rev() {
        if l.separates() {
            bounded = true;
            break;
        }
        if !l.empty() && !l.border {
            out.push(l.s.trim().to_string());
        }
        if out.len() >= 30 {
            break;
        }
    }
    if !bounded {
        out.truncate(14);
    }
    out.reverse();
    (out, bounded)
}

fn detail(context: &[String], bounded: bool, text: &str) -> Option<String> {
    let marked = context.iter().rev().find(|l| l.starts_with("$ ") || l.starts_with("? "));
    if let Some(l) = marked {
        return Some(l.trim_start_matches("? ").into());
    }
    let top: Vec<&str> =
        context.iter().filter(|l| *l != text).take(2).map(String::as_str).collect();
    (bounded && !top.is_empty()).then(|| top.join(" · "))
}

fn numbered_menu(lines: &[Line]) -> Option<Question> {
    let marked = lines.iter().rposition(|l| numbered(l).is_some_and(|n| n.marked))?;
    let m = numbered(&lines[marked])?;
    let col = m.col;
    // Sobe até a opção 1.
    let (mut first, mut left) = (marked, m.n.checked_sub(1)?);
    for i in (0..marked).rev() {
        if left == 0 {
            break;
        }
        match numbered(&lines[i]) {
            Some(o) if o.col == col && o.n == left && !o.marked => {
                (first, left) = (i, left - 1);
            }
            _ if lines[i].empty() || lines[i].border || lines[i].indent() > col => {}
            _ => break,
        }
    }
    if left != 0 {
        return None;
    }
    let mut choices: Vec<(String, String)> = vec![];
    let mut end = lines.len();
    let mut skipped = false;
    for (i, l) in lines.iter().enumerate().skip(first) {
        match numbered(l) {
            Some(o) if o.col == col && o.n == choices.len() + 1 && (!o.marked || i == marked) => {
                choices.push((without_shortcut(o.label), o.label.to_string()));
                skipped = false;
            }
            _ if l.border && l.s.contains(['╰', '└']) => {
                end = i;
                break;
            }
            _ if l.empty() || l.border => skipped = true,
            _ if l.indent() > col => {
                let (_, full) = choices.last_mut()?;
                full.push(' ');
                full.push_str(l.s.trim());
                skipped = false;
            }
            // Outra coisa colada à lista, sem ser rodapé: é texto corrido.
            _ if !skipped && !footer(&l.s) => return None,
            _ => {
                end = i;
                break;
            }
        }
    }
    if choices.len() < 2 || marked >= end || numbered(&lines[marked])?.n > choices.len() {
        return None;
    }
    // Depois das opções só rodapé. Com a caixa fechada, sobra a barra de estado.
    let (mut closed, mut leftover, mut has_footer) = (false, 0, false);
    for l in &lines[end..] {
        if l.border && l.s.contains(['╰', '└']) && lines[marked].framed {
            closed = true;
        } else if l.border && l.s.contains(['╭', '┌']) {
            return None;
        } else if l.empty() || l.border {
            continue;
        } else if numbered(l).is_some() {
            return None;
        } else if footer(&l.s) {
            has_footer = true;
        } else {
            leftover += 1;
            if !closed || leftover > 4 {
                return None;
            }
        }
    }
    let question = lines[..first]
        .iter()
        .enumerate()
        .rev()
        .take(14)
        .take_while(|(_, l)| !l.separates())
        .find(|(_, l)| l.s.trim().ends_with('?'));
    let (place, text) = match question {
        Some((i, l)) => (i + 1, l.s.trim().to_string()),
        // Sem interrogação, só o rodapé garante que é um menu.
        None if has_footer => {
            // Sem cruzar a linha da caixa de entrada: acima dela é a conversa.
            let l = lines[..first]
                .iter()
                .rev()
                .take_while(|l| !l.separates())
                .find(|l| !l.empty() && !l.border)?;
            (first, l.s.trim().to_string())
        }
        None => return None,
    };
    let (above, bounded) = context(lines, place);
    let mut all = above.clone();
    all.extend(lines[place..first].iter().map(|l| l.s.trim().to_string()));
    all.retain(|l| !l.is_empty());
    let detail = detail(&all, bounded, &text);
    // Caixas de marcar não se respondem com um toque só.
    let multiple = choices
        .iter()
        .any(|(r, _)| ["[ ]", "[x]", "[X]", "[✔]", "☐", "☒"].iter().any(|p| r.starts_with(p)));
    let choices = if multiple || choices.len() > 9 {
        // Sem botões, as opções ainda distinguem uma pergunta da outra. As caixas não.
        all.extend(choices.into_iter().map(|(_, full)| {
            let unmarked = full.trim_start_matches(['[', ']', 'x', 'X', '✔', ' ', '☐', '☒']);
            unmarked.to_string()
        }));
        vec![]
    } else {
        const DIGITS: [&str; 9] = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];
        choices
            .into_iter()
            .zip(DIGITS)
            .filter(|((r, _), _)| {
                // Abrem um campo de texto: isso se faz no terminal.
                let r = r.to_lowercase();
                !["type something", "type your", "chat about this", "other"]
                    .iter()
                    .any(|p| r.starts_with(p))
            })
            .map(|((label, full), d)| Choice { label, full, reply: Reply::Key(d) })
            .collect()
    };
    Some(Question { text, detail, context: all.join("\n"), choices, marked: 0 })
}

fn yes_no_question(lines: &[Line]) -> Option<Question> {
    let last = lines.iter().rposition(|l| !l.empty() && !l.border)?;
    let line = lines[last].s.trim();
    let below = line.to_ascii_lowercase();
    let shapes: [(&str, &str, &str); 8] = [
        ("(y/n)", "y", "n"),
        ("[y/n]", "y", "n"),
        ("(s/n)", "s", "n"),
        ("[s/n]", "s", "n"),
        ("(y/n/a)", "y", "n"),
        ("[y/n/t]", "y", "n"),
        ("(yes/no)", "yes", "no"),
        ("[yes/no]", "yes", "no"),
    ];
    let (at, shape, yes, no) =
        shapes.into_iter().find_map(|(f, s, n)| Some((below.rfind(f)?, f, s, n)))?;
    // Depois da marca só pontuação: “(y/n) y” já foi respondida.
    let after = below[at + shape.len()..].trim();
    let after = after.trim_start_matches("[yes]").trim_start_matches("[no]");
    if !after.chars().all(|c| "?: ".contains(c)) {
        return None;
    }
    let tap = yes.len() == 1 && ["press ", "pressione", "tecle"].iter().any(|p| below.contains(p));
    let reply = |r| if tap { Reply::Key(r) } else { Reply::Line(r) };
    let mut text = line[..at].trim().to_string();
    if text.chars().count() < 3 {
        let before = lines[..last].iter().rev().find(|l| !l.empty() && !l.border);
        text = before.map_or_else(|| line.into(), |l| l.s.trim().into());
    }
    let (mut above, _) = context(lines, last);
    let cut = above.len().saturating_sub(8);
    above.drain(..cut);
    let choice =
        |label: &str, r| Choice { label: label.into(), full: label.into(), reply: reply(r) };
    Some(Question {
        text,
        detail: None,
        context: above.join("\n"),
        choices: vec![choice("Sim", yes), choice("Não", no)],
        marked: 0,
    })
}

/// Menu sem número. Exige a pergunta, o rodapé de menu e opções alinhadas.
fn arrow_list(lines: &[Line]) -> Option<Question> {
    // Coluna do texto da opção e se ela está marcada.
    let item = |l: &Line| -> Option<(usize, bool, String)> {
        if l.border || l.empty() || numbered(l).is_some() {
            return None;
        }
        let rest = l.s.trim_start();
        match rest.strip_prefix(['❯', '›']) {
            Some(after) => {
                let text = after.trim_start();
                let col = l.indent() + 1 + after.chars().count() - text.chars().count();
                (!text.is_empty()).then(|| (col, true, text.to_string()))
            }
            None => Some((l.indent(), false, rest.to_string())),
        }
    };
    let marked = lines.iter().rposition(|l| item(l).is_some_and(|i| i.1))?;
    let col = item(&lines[marked])?.0;
    let pair = |l: &Line| {
        item(l).filter(|(c, m, t)| *c == col && !m && !t.ends_with(['?', ':']) && !footer(t))
    };
    let first = marked - lines[..marked].iter().rev().take_while(|l| pair(l).is_some()).count();
    let end = marked + 1 + lines[marked + 1..].iter().take_while(|l| pair(l).is_some()).count();
    let labels: Vec<String> = lines[first..end].iter().filter_map(|l| Some(item(l)?.2)).collect();
    if !(2..=8).contains(&labels.len()) || labels.iter().any(|r| r.chars().count() > 80) {
        return None;
    }
    let (place, question) = lines[..first].iter().enumerate().rev().find(|(_, l)| !l.empty())?;
    let text = question.s.trim().trim_start_matches("? ").to_string();
    let below = text.to_lowercase();
    let tip = below.contains("arrow keys") || below.contains('↑');
    if question.border || !(text.ends_with('?') || tip) {
        return None;
    }
    let mut has_footer = tip;
    for l in lines[end..].iter().filter(|l| !l.empty() && !l.border) {
        if !footer(&l.s) {
            return None;
        }
        has_footer = true;
    }
    if !has_footer {
        return None;
    }
    let (above, bounded) = context(lines, place);
    Some(Question {
        detail: detail(&above, bounded, &text),
        context: above.join("\n"),
        text,
        choices: labels
            .into_iter()
            .enumerate()
            .map(|(i, r)| Choice { label: r.clone(), full: r, reply: Reply::Arrows(i) })
            .collect(),
        marked: marked - first,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(screen: &str) -> Key {
        read(screen).unwrap().key()
    }

    #[test]
    fn a_redraw_keeps_the_key() {
        let same = [
            CLAUDE.replace("● Vou", "  Vou"),
            CLAUDE.replace(" ❯ 1.", "   1.").replace("   2.", " ❯ 2."),
        ];
        for screen in same {
            assert_eq!(key(CLAUDE), key(&screen), "{screen}");
        }
        let screen = |above: &str| format!("{above}\n\nSeguir?\n❯ 1. Sim\n  2. Não\n");
        let quiet = key(&screen("● Teste"));
        for above in ["○ Teste", "Teste\n✻ Pensando… 2s", "• Teste\n⠙ Working (3s)"] {
            assert_eq!(quiet, key(&screen(above)), "{above}");
        }
        assert_eq!(
            key(&screen("⎿ Rodando… (12s)")),
            key(&screen("⎿ Rodando… (1m 3s)")),
            "o relógio andou"
        );
        // A mesma pergunta numa tela mais estreita.
        assert_eq!(
            key("Rodar o teste de frete agora? (y/n)").whole,
            key("Rodar o teste\nde frete agora? (y/n)").whole
        );
    }

    #[test]
    fn another_request_has_another_key() {
        assert_ne!(key(CLAUDE), key(&CLAUDE.replace("rm -rf build", "rm -rf src")));
        let wait = |s: &str| format!("$ sleep {s}\n\nSeguir?\n❯ 1. Sim\n  2. Não\n");
        assert_ne!(key(&wait("5s")), key(&wait("50s")), "o tempo é parte do comando");
        assert_ne!(key(&wait("… 5s")), key(&wait("… 50s")));
        let boxes = |a: &str, b: &str| {
            format!("Quais?\n❯ 1. [{a}] {b}\n  2. [ ] dois\n\n  Enter to select\n")
        };
        assert_eq!(key(&boxes(" ", "um")), key(&boxes("x", "um")));
        assert_ne!(key(&boxes(" ", "um")), key(&boxes(" ", "três")));
    }

    #[test]
    fn a_question_without_buttons_has_a_key() {
        let screen =
            |a: &str, b: &str| format!("Escolha\n{a} 1. um\n{b} 2. dois\nenter to confirm");
        assert_eq!(loose_key(&screen("❯", " ")), loose_key(&screen(" ", "❯")));
        assert_ne!(loose_key("Apagar a? [y/N] x"), loose_key("Apagar b? [y/N] x"));
    }

    fn labels(p: &Question) -> Vec<&str> {
        p.choices.iter().map(|o| o.label.as_str()).collect()
    }

    const CLAUDE: &str = "\
● Vou limpar a pasta de build.

────────────────────────────────────────
 Bash command

   rm -rf build
   Remove build directory

 Do you want to proceed?
 ❯ 1. Yes
   2. Yes, and don't ask again for rm commands in
      /home/demo/loja
   3. No, and tell Claude what to do differently (esc)

 Esc to cancel · Tab to amend
";

    #[test]
    fn claude_permission() {
        let p = read(CLAUDE).unwrap();
        assert_eq!(p.text, "Do you want to proceed?");
        assert_eq!(p.detail.as_deref(), Some("Bash command · rm -rf build"));
        assert_eq!(
            labels(&p),
            [
                "Yes",
                "Yes, and don't ask again for rm commands in",
                "No, and tell Claude what to do differently"
            ]
        );
        assert!(p.choices[1].full.ends_with("/home/demo/loja"));
        assert_eq!(p.choices[2].reply, Reply::Key("3"));
        // Outro comando é outra pergunta, ainda que o texto e as opções se repitam.
        assert_ne!(p, read(&CLAUDE.replace("rm -rf build", "rm -rf src")).unwrap());
        // Mover a marca não é outra pergunta.
        let moved = CLAUDE.replace(" ❯ 1.", "   1.").replace("   2.", " ❯ 2.");
        assert_eq!(p, read(&moved).unwrap());
    }

    #[test]
    fn claude_boxed_and_edit_diff() {
        let boxed = "╭──────────────────────╮\n│ Edit file            │\n│ src/a.rs             │\n│ Do you want to make this edit to a.rs? │\n│ ❯ 1. Yes             │\n│   2. No (esc)        │\n╰──────────────────────╯\n";
        let p = read(boxed).unwrap();
        assert_eq!(labels(&p), ["Yes", "No"]);
        assert_eq!(p.detail.as_deref(), Some("Edit file · src/a.rs"));
        let diff = "─────────\n Edit file\n src/frete.rs\n╌╌╌╌╌╌╌╌╌\n 1  fn a() {\n 2 -    1.\n 2 +    2. novo\n╌╌╌╌╌╌╌╌╌\n Do you want to make this edit to frete.rs?\n ❯ 1. Yes\n   2. No\n";
        let p = read(diff).unwrap();
        assert_eq!(labels(&p), ["Yes", "No"]);
        assert_ne!(p, read(&diff.replace("src/frete.rs", "src/outro.rs")).unwrap());
    }

    #[test]
    fn claude_choice_hides_free_text() {
        let screen = "──────\n ☐ Banco\n\n Qual banco usar?\n\n ❯ 1. SQLite\n      Um arquivo só.\n   2. Postgres\n      Precisa de servidor.\n   3. Type something.\n──────\n   4. Chat about this\n\n Enter to select · ↑/↓ to navigate · Esc to cancel\n";
        let p = read(screen).unwrap();
        assert_eq!(p.text, "Qual banco usar?");
        assert_eq!(labels(&p), ["SQLite", "Postgres"]);
        assert!(p.choices[0].full.contains("Um arquivo só."));
    }

    #[test]
    fn codex_approval() {
        let screen = "  Would you like to run the following command?\n\n  $ rm -rf target\n\n› 1. Yes, proceed (y)\n  2. Yes, and don't ask again for commands that start with `rm` (p)\n  3. No, and tell Codex what to do differently (esc)\n\n  Press enter to confirm or esc to cancel\n";
        let p = read(screen).unwrap();
        assert_eq!(p.text, "Would you like to run the following command?");
        assert_eq!(p.detail.as_deref(), Some("$ rm -rf target"));
        assert_eq!(labels(&p)[0], "Yes, proceed");
        assert_eq!(p.choices.len(), 3);
    }

    #[test]
    fn gemini_dialog() {
        let screen = "╭──────────────────────────────╮\n│ ? Shell rm -rf dist          │\n│                              │\n│ Allow execution of: 'rm'?    │\n│                              │\n│ ● 1. Yes, allow once         │\n│   2. Yes, allow always       │\n│   3. No, suggest changes (esc) │\n╰──────────────────────────────╯\n ⠏ Waiting for user confirmation...\n\n ~/loja (main)     no sandbox     gemini-2.5-pro\n";
        let p = read(screen).unwrap();
        assert_eq!(labels(&p), ["Yes, allow once", "Yes, allow always", "No, suggest changes"]);
        assert_eq!(p.detail.as_deref(), Some("Shell rm -rf dist"));
    }

    #[test]
    fn yes_or_no() {
        let p = read("aviso\nApply patch? [y/N] \n").unwrap();
        assert_eq!(p.text, "Apply patch?");
        assert_eq!(p.choices[0].reply, Reply::Line("y"));
        assert_eq!(p.choices[1].reply, Reply::Line("n"));
        assert_eq!(read("Continuar (s/n)?").unwrap().choices[0].reply, Reply::Line("s"));
        assert_eq!(read("Are you sure (yes/no)?").unwrap().choices[0].reply, Reply::Line("yes"));
        assert_eq!(
            read("Overwrite? Press y or n (y/n)").unwrap().choices[0].reply,
            Reply::Key("y")
        );
        assert!(read("Apply patch? [y/N] y").is_none(), "já respondida");
        assert!(read("Responda (y/n) quando quiser.\n\n> \n").is_none(), "não é o fim da tela");
        assert!(read("o sufixo (y/n) indica a escolha").is_none());
    }

    #[test]
    fn arrow_menu() {
        let screen = "? Which template? (Use arrow keys)\n❯ minimal\n  completo\n  nenhum\n";
        let p = read(screen).unwrap();
        assert_eq!(labels(&p), ["minimal", "completo", "nenhum"]);
        assert_eq!((p.marked, p.choices[2].reply), (0, Reply::Arrows(2)));
        let footer = "Trocar de branch?\n  main\n› outra\n\n  enter to select · esc to cancel\n";
        let p = read(footer).unwrap();
        assert_eq!((labels(&p), p.marked), (vec!["main", "outra"], 1));
    }

    #[test]
    fn what_is_not_a_menu() {
        for screen in [
            // Lista numa resposta.
            "● Fiz três coisas:\n\n  1. Corrigi o frete\n  2. Atualizei o teste\n  3. Rodei tudo\n\nQuer que eu abra o PR?\n\n> \n",
            // Diff com números.
            "  12 - let a = 1.\n  13 + let a = 2.\n> 1. citado\n\n  ? for shortcuts\n",
            // Citação em markdown.
            "Posso fazer isto?\n> 1. um\n> 2. dois\n",
            // Rascunho com lista na caixa de entrada.
            "Qual o próximo passo?\n────────\n> 1. testar\n  2. publicar\n────────\n  ? for shortcuts\n",
            "────\n❯ 1. testar\n  2. publicar\n────\n  esc to interrupt\n",
            "Pronto.\n────\n❯ 1. testar\n  2. publicar\n────\n  ⏵⏵ accept edits on (shift+tab to cycle)\n",
            "Pronto.\n────\n❯ 1. testar\n  2. publicar\n────\n  esc to clear\n",
            "Quer que eu siga?\n\n› 1. testar\n  2. publicar\n\n  100% context left\n",
            // Menu já respondido, ainda visível acima.
            "Seguir?\n❯ 1. Sim\n  2. Não\n● Pronto, feito.\n\n> \n",
            // Prompt vazio e texto solto.
            "Tudo certo?\n❯ \n  ? for shortcuts\n",
            "❯ git status\n  nada a fazer\n",
        ] {
            assert!(read(screen).is_none(), "{screen:?} -> {:?}", read(screen));
        }
    }

    #[test]
    fn checkboxes_have_no_buttons() {
        let screen =
            "Quais instalar?\n❯ 1. [ ] um\n  2. [ ] dois\n\n  Enter to select · Esc to cancel\n";
        assert!(read(screen).unwrap().choices.is_empty());
        assert_eq!(summary(screen).as_deref(), Some("Quais instalar?"));
    }
}
