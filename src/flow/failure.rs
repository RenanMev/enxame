//! Quando duas falhas do teste são a mesma. Compara o código, o comando e o que o
//! diagnóstico tem de estável; na dúvida são diferentes, e o teto de tentativas segura.

/// Resume a falha num número que pode ser gravado: não muda entre versões do app nem
/// guarda a saída do teste. A ordem das linhas não conta, porque testes rodam em paralelo.
pub fn fingerprint(code: i32, command: &str, output: &str) -> u64 {
    let plain = without_colors(output);
    let mut lines: Vec<String> = plain.lines().map(stable_line).filter(|l| !l.is_empty()).collect();
    lines.sort_unstable();
    let mut hash = Fnv::default();
    hash.add(&code.to_le_bytes());
    hash.add(command.trim().as_bytes());
    for line in &lines {
        hash.add(line.as_bytes());
    }
    hash.0
}

/// FNV-1a. O hash da biblioteca padrão pode mudar de uma versão do Rust para outra.
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    fn add(&mut self, bytes: &[u8]) {
        // O 0xff não existe em UTF-8: separa uma parte da outra.
        for byte in bytes.iter().chain(&[0xff]) {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

fn without_colors(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                chars.by_ref().find(|c| ('@'..='~').contains(c));
            }
            Some(']') => {
                // Título ou link: acaba em BEL ou em ESC \.
                while let Some(c) = chars.next() {
                    if c == '\x07' || c == '\x1b' && chars.next_if_eq(&'\\').is_some() {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// A linha sem o que muda a cada execução. Os outros números ficam: a contagem de falhas
/// e o número da linha dizem se houve progresso.
fn stable_line(line: &str) -> String {
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    while at < line.len() {
        let rest = &line[at..];
        let before = line[..at].chars().next_back();
        if let Some((len, mark)) = volatile(before, &line[..at], rest) {
            out.push_str(mark);
            at += len;
        } else {
            let c = rest.chars().next().unwrap_or(' ');
            out.push(c);
            at += c.len_utf8();
        }
    }
    out
}

/// Quantos bytes do começo de `rest` mudam a cada execução, e o que fica no lugar.
fn volatile(before: Option<char>, head: &str, rest: &str) -> Option<(usize, &'static str)> {
    if let Some(len) = temporary(head, rest) {
        return Some((len, "<tmp>"));
    }
    // No meio de uma palavra ou de um número não começa nada.
    if before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.')) {
        return None;
    }
    let found = uuid(rest).map(|n| (n, "<id>"));
    let found = found.or_else(|| address(rest).map(|n| (n, "<endereço>")));
    let found = found.or_else(|| moment(before, rest).map(|n| (n, "<hora>")));
    let found = found.or_else(|| duration(rest).map(|n| (n, "<tempo>")));
    found.or_else(|| labeled(head, rest))
}

fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

/// O texto acaba aqui, sem continuar em outra letra ou número.
fn ends(rest: &str) -> bool {
    !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')
}

fn uuid(text: &str) -> Option<usize> {
    let mut at = 0;
    for (i, size) in [8, 4, 4, 4, 12].into_iter().enumerate() {
        if i > 0 {
            at += text[at..].starts_with('-').then_some(1)?;
        }
        let part = text.get(at..at + size)?;
        at += part.bytes().all(|b| b.is_ascii_hexdigit()).then_some(size)?;
    }
    ends(&text[at..]).then_some(at)
}

/// Um número curto como 0x1F costuma ser um valor do teste, não um endereço.
fn address(text: &str) -> Option<usize> {
    let hex = text.strip_prefix("0x")?;
    let size = hex.bytes().take_while(u8::is_ascii_hexdigit).count();
    (size >= 6 && ends(&hex[size..])).then_some(size + 2)
}

/// `2026-12-28`, `2026/12/28 10:00`, `2026-12-28T10:00:00.1Z` ou `10:00:00`.
fn moment(before: Option<char>, text: &str) -> Option<usize> {
    if let Some(day) = date(text) {
        let time = text[day..]
            .strip_prefix(['T', ' '])
            .and_then(|t| clock(t, false))
            .map_or(0, |size| size + 1);
        return (time > 0 || ends(&text[day..])).then_some(day + time);
    }
    // Depois de dois-pontos pode ser linha e coluna.
    clock(text, true).filter(|_| before != Some(':'))
}

fn date(text: &str) -> Option<usize> {
    let b = text.as_bytes();
    let mark = *b.get(4).filter(|m| matches!(m, b'-' | b'/'))?;
    let shape = digits(text) == 4 && digits(&text[5..]) == 2 && b.get(7) == Some(&mark);
    (shape && digits(&text[8..]) == 2).then_some(10)
}

/// Sem os segundos, `12:34` também pode ser linha e coluna: só vale junto de uma data.
fn clock(text: &str, seconds: bool) -> Option<usize> {
    let two = |at: usize| text.get(at..).is_some_and(|t| digits(t) == 2);
    let colon = |at: usize| text.as_bytes().get(at) == Some(&b':');
    if !(two(0) && colon(2) && two(3)) {
        return None;
    }
    let mut at = 5;
    if colon(5) && two(6) {
        at = 8;
        let part = text[at..].strip_prefix(['.', ',']).map_or(0, digits);
        at += if part > 0 { part + 1 } else { 0 };
    } else if seconds {
        return None;
    }
    if text[at..].starts_with('Z') {
        at += 1;
    } else if let Some(zone) = text[at..].strip_prefix(['+', '-']) {
        at += match (digits(zone), zone.as_bytes().get(2)) {
            (4, _) => 5,
            (2, Some(b':')) if digits(&zone[3..]) == 2 => 6,
            _ => 0,
        };
    }
    ends(&text[at..]).then_some(at)
}

/// `0.03s`, `12 ms`, `1m 3s`, `2 segundos`.
fn duration(text: &str) -> Option<usize> {
    const NEAR: [&str; 7] = ["ns", "us", "µs", "ms", "s", "m", "h"];
    const FAR: [&str; 14] = [
        "ns", "us", "µs", "ms", "s", "sec", "secs", "second", "seconds", "min", "mins", "minutes",
        "segundo", "segundos",
    ];
    let mut end = None;
    let mut at = 0;
    loop {
        let whole = digits(&text[at..]);
        if whole == 0 {
            return end;
        }
        let mut size = at + whole;
        let part = text[size..].strip_prefix(['.', ',']).map_or(0, digits);
        size += if part > 0 { part + 1 } else { 0 };
        let (space, units) =
            if text[size..].starts_with(' ') { (1, &FAR[..]) } else { (0, &NEAR[..]) };
        let unit = &text[size + space..];
        let word = unit.find(|c: char| !c.is_alphabetic()).unwrap_or(unit.len());
        // `2m30s`: a unidade encosta no próximo número.
        let known = |w: &&str| units.contains(w) || space == 0 && FAR.contains(w);
        let Some(word) = Some(&unit[..word]).filter(known) else { return end };
        at = size + space + word.len();
        if text[at..].starts_with('_') {
            return end;
        }
        end = Some(at);
        if text[at..].starts_with(' ') {
            at += 1;
        }
    }
}

/// Um número que só o texto antes dele explica: `pid 123`, `duration_ms: 4.2`, `==123==`
/// e o número da thread num pânico do Rust.
fn labeled(head: &str, rest: &str) -> Option<(usize, &'static str)> {
    let whole = digits(rest);
    let after = rest.get(whole..).filter(|a| whole > 0 && !a.starts_with(char::is_alphabetic))?;
    if head.ends_with("==") && after.starts_with("==")
        || head.ends_with("' (") && after.starts_with(") panicked")
    {
        return Some((whole, "<pid>"));
    }
    let label = head.trim_end_matches([' ', ':', '=', '"', '\'']);
    if label.len() == head.len() {
        return None;
    }
    let label = label.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next()?.to_lowercase();
    if label == "pid" || label == "ppid" {
        return Some((whole, "<pid>"));
    }
    if label.starts_with("duration") || label.starts_with("elapsed") {
        let part = after.strip_prefix('.').map_or(0, digits);
        return Some((whole + if part > 0 { part + 1 } else { 0 }, "<tempo>"));
    }
    None
}

/// O nome sorteado de uma pasta temporária, ou de um arquivo solto na raiz delas. O resto
/// do caminho fica: `/tmp/x/caso2` e `/tmp/x/caso3` são falhas diferentes.
fn temporary(head: &str, rest: &str) -> Option<usize> {
    if !head.ends_with('/') {
        return None;
    }
    let path = head.rsplit([' ', '"', '\'', '`', '(', '=']).next()?;
    let roots = ["/tmp/", "/var/folders/"];
    let inside = roots.iter().find_map(|r| path.find(r).map(|at| &path[at + r.len()..]))?;
    let size = rest
        .find(|c: char| !c.is_alphanumeric() && !matches!(c, '.' | '-' | '_'))
        .unwrap_or(rest.len());
    let name = rest[..size].trim_end_matches('.');
    let folder = rest[size..].starts_with('/');
    ((folder || inside.is_empty()) && random(name)).then_some(name.len())
}

/// `.tmpAb12Cd`, `tmp.x8Kq`, `pytest-12`, `loja-Ab12Cd` ou `TestFrete123456789`.
fn random(name: &str) -> bool {
    let bare = name.trim_start_matches('.');
    if bare.len() > 3 && bare.starts_with("tmp") {
        return true;
    }
    if bare.strip_prefix("pytest-").is_some_and(|n| digits(n) == n.len()) {
        return true;
    }
    if bare.split(|c: char| !c.is_ascii_digit()).any(|run| run.len() >= 6) {
        return true;
    }
    let Some((_, tail)) = bare.rsplit_once(['-', '.', '_']) else { return false };
    let has = |test: fn(char) -> bool| tail.chars().skip(1).any(test);
    tail.len() >= 6
        && tail.chars().all(char::is_alphanumeric)
        && (has(|c| c.is_ascii_digit()) || has(char::is_uppercase) && has(char::is_lowercase))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: &str, b: &str) -> bool {
        fingerprint(1, "cargo test", a) == fingerprint(1, "cargo test", b)
    }

    #[test]
    fn what_changes_on_every_run_does_not_count() {
        for (a, b) in [
            ("[2026-12-28T10:00:00.123Z] erro", "[2026-12-29T23:59:01.9+03:00] erro"),
            ("2026/12/28 10:00 erro", "2026/12/28 10:01 erro"),
            ("10:00:00 erro", "11:22:33,456 erro"),
            ("1 failed; finished in 0.03s", "1 failed; finished in 12.40s"),
            ("falhou (12 ms)", "falhou (7 ms)"),
            ("Time: 1m 3s", "Time: 58s"),
            ("levou 2m30s", "levou 1m02s"),
            ("duration_ms 45.31", "duration_ms 9"),
            ("em 0x7ffd1234abcd", "em 0x55aa00112233"),
            ("id 0b9f2c1e-1111-4222-8333-444455556666", "id ffffffff-1111-4222-8333-44445555aaaa"),
            ("pid 1234 morreu", "pid 98 morreu"),
            ("PID=1234", "PID=77"),
            ("==1234==ERROR", "==99==ERROR"),
            ("thread 'main' (123) panicked at a.rs:3", "thread 'main' (4567) panicked at a.rs:3"),
            ("em /tmp/.tmpAbC12x/a.txt", "em /tmp/.tmpZZk0Qp/a.txt"),
            ("em \"/tmp/loja-Ab12Cd\"", "em \"/tmp/loja-Zx98Yw\""),
            ("/tmp/pytest-of-eu/pytest-12/a", "/tmp/pytest-of-eu/pytest-13/a"),
            ("\x1b[31merro\x1b[0m", "erro"),
            ("\x1b]0;título\x07erro", "erro"),
            ("  a   b\n\n", "a b"),
            ("teste a\nteste b", "teste b\nteste a"),
        ] {
            assert!(same(a, b), "{a:?} e {b:?}: {:?} {:?}", stable_line(a), stable_line(b));
        }
    }

    #[test]
    fn what_shows_progress_counts() {
        for (a, b) in [
            ("3 failed", "2 failed"),
            ("a.rs:12:5", "a.rs:13:5"),
            ("a.rs:12:34:56", "a.rs:12:34:57"),
            ("main.c(12:34)", "main.c(12:35)"),
            ("esperava 0x1F", "esperava 0x2F"),
            ("esperava 3, veio 4", "esperava 3, veio 5"),
            ("versão 1.2.3", "versão 1.2.4"),
            ("/tmp/x/caso2", "/tmp/x/caso3"),
            ("/repo/loja-Ab12Cd/a", "/repo/loja-Zx98Yw/a"),
            ("teste_3s falhou", "teste_4s falhou"),
            ("3 meses", "4 meses"),
            ("a\na", "a"),
            ("a b", "ab"),
        ] {
            assert!(!same(a, b), "{a:?} e {b:?}: {:?}", stable_line(a));
        }
    }

    #[test]
    fn code_and_command_are_part_of_it() {
        let base = fingerprint(1, "a", "x");
        assert_ne!(base, fingerprint(2, "a", "x"));
        assert_ne!(base, fingerprint(1, "b", "x"));
        assert_ne!(fingerprint(1, "ab", ""), fingerprint(1, "a", "b"));
        assert_eq!(base, fingerprint(1, " a\n", "x"));
    }

    /// O valor fica gravado: se mudar, uma falha antiga deixa de ser reconhecida.
    #[test]
    fn the_number_is_stable() {
        let mut hash = Fnv::default();
        hash.add(b"");
        assert_eq!(hash.0, 0xaf64_724c_8602_eb6e);
    }

    #[test]
    fn odd_text_does_not_break_it() {
        for text in
            ["\x1b", "\x1b[", "\x1b]x", "2026-", "ção 1µ", "0x", "12:", "/tmp/", "é=1", "→9"]
        {
            fingerprint(1, "x", text);
        }
    }
}
