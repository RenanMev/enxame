//! Levar o trabalho adiante: commit, push e PR, comentários no diff e abrir no
//! editor. Tudo bloqueia; chame fora da thread da interface.

use std::{
    ffi::OsString,
    os::unix::process::CommandExt as _,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{anyhow, bail, Context as _, Result};

use crate::{
    git::{self, DiffLine, LineKind},
    harness,
    process::{self, Output},
    text::clean,
};

const QUICK: Duration = Duration::from_secs(30);
const NETWORK: Duration = Duration::from_secs(120);
/// Hooks de commit podem rodar a suíte de testes inteira.
const HOOKS: Duration = Duration::from_secs(600);

/// Roda sem terminal de controle: nem o git, nem o ssh, nem o gh têm onde perguntar.
fn run(
    program: &Path,
    dir: &Path,
    args: &[&str],
    path: &str,
    timeout: Duration,
    english: bool,
) -> Result<Output> {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .args(args)
        .env("PATH", path)
        // Sem isto, o `status` a cada poucos segundos disputaria o índice com o agente.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        // Vazio: o git não chama nenhum programa que peça senha numa janela.
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1");
    if english {
        cmd.env("LC_ALL", "C");
    }
    process::run(cmd, timeout)
}

fn git_run(dir: &Path, args: &[&str], path: &str, timeout: Duration) -> Result<Output> {
    let mut all =
        vec!["-c", "core.quotepath=false", "-c", "color.ui=false", "-c", "color.diff=false"];
    all.extend(args);
    run(Path::new("git"), dir, &all, path, timeout, true)
}

/// A saída, se o comando deu certo.
fn ask(dir: &Path, args: &[&str], path: &str) -> Option<String> {
    let out = git_run(dir, args, path, QUICK).ok()?;
    out.ok.then(|| out.stdout.trim_end().to_string())
}

fn count(dir: &Path, range: &[&str], path: &str) -> usize {
    let mut args = vec!["rev-list", "--count"];
    args.extend(range);
    ask(dir, &args, path).and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// Algo que ainda não foi commitado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    /// `A`, `M` ou `D`.
    pub code: char,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Repo {
    /// `None` com o HEAD solto.
    pub branch: Option<String>,
    pub pending: Vec<Pending>,
    pub conflicts: bool,
    pub remote: Option<String>,
    /// A branch já existe no remoto.
    pub on_remote: bool,
    pub unpushed: usize,
    pub default_branch: Option<String>,
    pub on_default: bool,
    /// Commits que um PR levaria.
    pub ahead: usize,
    pub head: String,
}

fn parse_status(text: &str) -> (Vec<Pending>, bool) {
    let (mut list, mut conflicts) = (Vec::new(), false);
    for entry in text.split('\0').filter(|e| e.len() > 3) {
        let (xy, file) = entry.split_at(3);
        let xy = &xy[..2];
        conflicts |= xy.contains('U') || xy == "AA" || xy == "DD";
        let code = match xy {
            "??" => 'A',
            _ if xy.contains('D') => 'D',
            _ if xy.contains('A') => 'A',
            _ => 'M',
        };
        list.push(Pending { code, path: file.into() });
    }
    (list, conflicts)
}

fn pick_remote(dir: &Path, branch: Option<&str>, path: &str) -> Option<String> {
    let names = ask(dir, &["remote"], path)?;
    let names: Vec<&str> = names.lines().collect();
    let config = |key: String| ask(dir, &["config", "--get", &key], path);
    let chosen = [
        branch.and_then(|b| config(format!("branch.{b}.pushRemote"))),
        config("remote.pushDefault".into()),
        branch.and_then(|b| config(format!("branch.{b}.remote"))),
        Some("origin".into()),
    ];
    chosen
        .into_iter()
        .flatten()
        .find(|r| names.contains(&r.as_str()))
        .or_else(|| names.first().map(|r| r.to_string()))
}

fn has_ref(dir: &Path, name: &str, path: &str) -> bool {
    ask(dir, &["show-ref", "--verify", "--quiet", name], path).is_some()
}

pub fn status(dir: &Path, base: Option<&str>, path: &str) -> Result<Repo> {
    let out = git_run(
        dir,
        &["status", "--porcelain", "-z", "--untracked-files=all", "--no-renames"],
        path,
        QUICK,
    )?;
    if !out.ok {
        bail!("{}", out.stderr.trim().trim_start_matches("fatal: "));
    }
    let (pending, conflicts) = parse_status(&out.stdout);
    let branch = ask(dir, &["symbolic-ref", "-q", "--short", "HEAD"], path);
    let head = ask(dir, &["rev-parse", "-q", "--verify", "HEAD"], path).unwrap_or_default();
    let remote = pick_remote(dir, branch.as_deref(), path);

    let default_branch = remote.as_ref().and_then(|r| {
        let link = format!("refs/remotes/{r}/HEAD");
        ask(dir, &["symbolic-ref", "-q", &link], path)
            .and_then(|t| t.strip_prefix(&format!("refs/remotes/{r}/")).map(String::from))
            .or_else(|| {
                ["main", "master"]
                    .into_iter()
                    .find(|b| has_ref(dir, &format!("refs/remotes/{r}/{b}"), path))
                    .map(String::from)
            })
    });
    let on_default = branch.as_deref().is_some_and(|b| match &default_branch {
        Some(d) => b == d,
        None => b == "main" || b == "master",
    });

    let tracking = match (&remote, &branch) {
        (Some(r), Some(b)) => Some(format!("refs/remotes/{r}/{b}")),
        _ => None,
    };
    let on_remote = tracking.as_ref().is_some_and(|t| has_ref(dir, t, path));
    let since_base = base.map(|b| count(dir, &[&format!("{b}..HEAD")], path));
    let unpushed = match (&remote, &tracking) {
        _ if head.is_empty() => 0,
        (_, Some(t)) if on_remote => count(dir, &[&format!("{t}..HEAD")], path),
        (Some(r), _) => count(dir, &["HEAD", "--not", &format!("--remotes={r}")], path),
        _ => since_base.unwrap_or_else(|| count(dir, &["HEAD"], path)),
    };
    let ahead = match (&remote, &default_branch) {
        (Some(r), Some(d)) => count(dir, &[&format!("refs/remotes/{r}/{d}..HEAD")], path),
        _ => since_base.unwrap_or(0),
    };

    Ok(Repo {
        branch,
        pending,
        conflicts,
        remote,
        on_remote,
        unpushed,
        default_branch,
        on_default,
        ahead,
        head,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pr {
    pub url: String,
    pub number: u64,
    /// `OPEN`, `MERGED` ou `CLOSED`.
    pub state: String,
    /// O último commit que o PR conhece.
    pub head: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrLook {
    Unknown,
    Absent,
    Found(Pr),
    /// Sem resposta do `gh`; o motivo aparece se a pessoa tentar abrir o PR.
    Failed(String),
}

/// O que o botão principal do painel faz agora.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    Commit,
    Push,
    OpenPr,
    ViewPr(Pr),
    Checking,
    Idle(String),
}

pub fn next(repo: &Repo, pr: &PrLook) -> Next {
    let Some(branch) = &repo.branch else {
        return Next::Idle(
            "HEAD solto, fora de qualquer branch. Crie uma com `git switch -c nome` para \
             commitar e enviar."
                .into(),
        );
    };
    if repo.conflicts {
        return Next::Idle("Há conflitos por resolver antes de commitar.".into());
    }
    if !repo.pending.is_empty() {
        return Next::Commit;
    }
    if repo.unpushed > 0 {
        return Next::Push;
    }
    if let PrLook::Found(found) = pr {
        // Já juntado, só vale enquanto não houver commits novos na branch.
        let current = found.state != "MERGED" || found.head == repo.head;
        if found.state != "CLOSED" && current {
            return Next::ViewPr(found.clone());
        }
    }
    if repo.on_default {
        return Next::Idle(format!(
            "Nada a enviar. Você está em {branch}, a branch principal: um PR precisa de outra."
        ));
    }
    if !repo.on_remote || repo.ahead == 0 {
        return Next::Idle("Nada para commitar nem enviar.".into());
    }
    match pr {
        PrLook::Unknown => Next::Checking,
        _ => Next::OpenPr,
    }
}

/// Commita tudo que está pendente, na branch e com os arquivos que a pessoa viu.
pub fn commit(dir: &Path, message: &str, branch: &str, seen: &[Pending], path: &str) -> Result<()> {
    if message.trim().is_empty() {
        bail!("Escreva a mensagem do commit.");
    }
    let repo = status(dir, None, path)?;
    same_branch(&repo, branch)?;
    if repo.conflicts {
        bail!("Há conflitos por resolver antes de commitar.");
    }
    if repo.pending.is_empty() {
        bail!("Nada para commitar.");
    }
    if repo.pending != seen {
        bail!(
            "Os arquivos mudaram desde que você abriu o commit. Confira a lista e tente de novo."
        );
    }
    if !git::has_identity(dir) {
        bail!(
            "O git não sabe quem é o autor. Rode `git config user.name \"Seu nome\"` e \
             `git config user.email voce@exemplo.com` num terminal."
        );
    }
    let added = git_run(dir, &["add", "-A"], path, QUICK)?;
    if !added.ok {
        bail!("O git add falhou:\n{}", added.all());
    }
    // Sem forçar o inglês: os hooks são da pessoa e escrevem acentos.
    let out =
        run(Path::new("git"), dir, &["commit", "-q", "-m", message.trim()], path, HOOKS, false)?;
    if !out.ok {
        bail!("O commit falhou. Saída do git e dos hooks:\n{}", out.all());
    }
    Ok(())
}

fn same_branch(repo: &Repo, expected: &str) -> Result<()> {
    match &repo.branch {
        None => bail!("HEAD solto: crie uma branch com `git switch -c nome`."),
        Some(b) if b != expected => {
            bail!("A branch mudou de {expected} para {b}. Confira e tente de novo.")
        }
        _ => Ok(()),
    }
}

/// Envia a branch. Nunca com `--force`.
pub fn push(dir: &Path, branch: &str, path: &str) -> Result<String> {
    let repo = status(dir, None, path)?;
    same_branch(&repo, branch)?;
    let Some(remote) = repo.remote else {
        bail!("Este repositório não tem remoto. Adicione um com `git remote add origin <url>`.");
    };
    // Nome completo e sem `+`: nenhuma configuração transforma isto em push forçado.
    let spec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let out = git_run(dir, &["push", "-u", "--", &remote, &spec], path, NETWORK)?;
    if !out.ok {
        bail!("{}", push_error(&out.all()));
    }
    Ok(format!("{remote}/{branch}"))
}

fn push_error(output: &str) -> String {
    let has = |words: &[&str]| words.iter().any(|w| output.contains(w));
    let why = if has(&["non-fast-forward", "fetch first", "stale info"]) {
        "Push rejeitado: o remoto tem commits que você não tem. Traga-os com \
         `git pull --rebase` num terminal e envie de novo."
    } else if has(&["[remote rejected]", "pre-receive hook declined", "protected branch"]) {
        "Push rejeitado pelo servidor."
    } else if has(&[
        "Authentication failed",
        "could not read Username",
        "terminal prompts disabled",
        "Permission denied (publickey",
    ]) {
        "Sem acesso ao remoto. Entre com `gh auth login` ou configure sua chave SSH num terminal."
    } else {
        "O push falhou."
    };
    format!("{why}\n{output}")
}

const NO_GH: &str =
    "O `gh` (GitHub CLI) não está instalado. Instale em https://cli.github.com e tente de novo.";

fn gh(dir: &Path, args: &[&str], path: &str, timeout: Duration) -> Result<Output> {
    let program = harness::find_program("gh", path).ok_or_else(|| anyhow!(NO_GH))?;
    run(&program, dir, args, path, timeout, true)
}

fn gh_error(what: &str, output: &str) -> String {
    if output.contains("gh auth login") || output.contains("not logged") {
        return "O `gh` está sem login. Rode `gh auth login` num terminal (Ctrl Shift T) e \
                tente de novo."
            .into();
    }
    format!("{what}\n{output}")
}

pub fn find_pr(dir: &Path, branch: &str, path: &str) -> Result<Option<Pr>> {
    let out =
        gh(dir, &["pr", "view", branch, "--json", "url,number,state,headRefOid"], path, QUICK)?;
    if !out.ok {
        if out.stderr.contains("no pull requests found") {
            return Ok(None);
        }
        bail!("{}", gh_error("Não consegui consultar o PR.", &out.all()));
    }
    let json: serde_json::Value =
        serde_json::from_str(&out.stdout).context("o gh devolveu algo que não entendi")?;
    let url = json["url"].as_str().filter(|u| web(u)).context("o gh não devolveu a URL do PR")?;
    Ok(Some(Pr {
        url: url.into(),
        number: json["number"].as_u64().unwrap_or(0),
        state: json["state"].as_str().unwrap_or("OPEN").into(),
        head: json["headRefOid"].as_str().unwrap_or_default().into(),
    }))
}

/// Só abre no navegador o que é página de verdade.
fn web(url: &str) -> bool {
    url.starts_with("https://")
}

pub fn create_pr(
    dir: &Path,
    title: &str,
    body: &str,
    head: &str,
    base: Option<&str>,
    path: &str,
) -> Result<Pr> {
    if title.trim().is_empty() {
        bail!("Escreva o título do PR.");
    }
    let mut args = vec!["pr", "create", "--title", title.trim(), "--body", body, "--head", head];
    if let Some(base) = base {
        args.extend(["--base", base]);
    }
    let out = gh(dir, &args, path, NETWORK)?;
    if !out.ok {
        bail!("{}", gh_error("Não consegui criar o PR.", &out.all()));
    }
    let url = out
        .stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| web(l))
        .context("o gh não devolveu a URL do PR")?;
    let number = url.rsplit('/').next().and_then(|n| n.parse().ok()).unwrap_or(0);
    Ok(Pr { url: url.into(), number, state: "OPEN".into(), head: String::new() })
}

fn verb(code: char) -> &'static str {
    match code {
        'A' => "adiciona",
        'D' => "remove",
        _ => "altera",
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn file_list(pending: &[Pending]) -> String {
    const SHOWN: usize = 10;
    let mut lines: Vec<String> =
        pending.iter().take(SHOWN).map(|p| format!("- {} {}", verb(p.code), p.path)).collect();
    if pending.len() > SHOWN {
        lines.push(format!("- e mais {}", pending.len() - SHOWN));
    }
    lines.join("\n")
}

/// Sugestão sem IA: o título da tarefa, ou o que os arquivos dizem.
pub fn suggest_message(title: Option<&str>, pending: &[Pending]) -> String {
    let title = title.map(|t| t.trim().trim_end_matches('…')).filter(|t| !t.is_empty());
    let subject = match (title, pending) {
        (Some(t), _) => {
            let mut chars = t.chars();
            chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
        (None, [one]) => {
            let v = verb(one.code);
            format!("{}{} {}", v[..1].to_uppercase(), &v[1..], file_name(&one.path))
        }
        (None, [a, b]) => format!("Atualiza {} e {}", file_name(&a.path), file_name(&b.path)),
        (None, _) => format!("Atualiza {} arquivos", pending.len()),
    };
    if pending.is_empty() {
        return subject;
    }
    format!("{subject}\n\n{}", file_list(pending))
}

/// Título e descrição propostos para o PR, a partir dos commits.
pub fn suggest_pr(dir: &Path, repo: &Repo, title: Option<&str>, path: &str) -> (String, String) {
    let range = match (&repo.remote, &repo.default_branch) {
        (Some(r), Some(d)) => format!("refs/remotes/{r}/{d}..HEAD"),
        _ => "HEAD~1..HEAD".into(),
    };
    let log = ask(dir, &["log", "--reverse", "--format=%s", &range], path).unwrap_or_default();
    let subjects: Vec<&str> = log.lines().collect();
    let files =
        ask(dir, &["diff", "--stat=72", &range.replace("..", "...")], path).unwrap_or_default();
    let title = match (subjects.as_slice(), title) {
        ([one], _) => one.to_string(),
        (_, Some(t)) => t.trim_end_matches('…').to_string(),
        ([first, ..], None) => first.to_string(),
        _ => repo.branch.clone().unwrap_or_default(),
    };
    let mut body = subjects.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n");
    if !files.is_empty() {
        body = format!("{body}\n\n```\n{files}\n```");
    }
    (title, body)
}

// ---- comentários no diff ----

/// A que linha um comentário se refere: o lado, o número e o texto dela.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub removed: bool,
    pub line: u32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: u64,
    pub file: String,
    pub anchor: Anchor,
    pub text: String,
}

pub fn anchor(line: &DiffLine) -> Option<Anchor> {
    let (removed, number) = match line.kind {
        LineKind::Removed => (true, line.old?),
        LineKind::Added | LineKind::Context => (false, line.new?),
        LineKind::Hunk | LineKind::Note => return None,
    };
    Some(Anchor { removed, line: number, text: line.text.clone() })
}

/// Onde a linha comentada está agora: a de mesmo texto mais perto do número antigo.
pub fn locate(lines: &[DiffLine], wanted: &Anchor) -> Option<usize> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| Some((i, anchor(l)?)))
        .filter(|(_, a)| a.removed == wanted.removed && a.text == wanted.text)
        .min_by_key(|(_, a)| a.line.abs_diff(wanted.line))
        .map(|(i, _)| i)
}

/// O texto entregue ao agente. Cada item diz a linha de agora, ou `None` se ela sumiu.
pub fn review_message(notes: &[(Note, Option<u32>)]) -> String {
    let mut out = String::from("Revisei o diff. Ajuste o que está nos comentários:");
    for (i, (note, now)) in notes.iter().enumerate() {
        let side = if note.anchor.removed { " (linha removida)" } else { "" };
        let place = match now {
            Some(n) => format!("linha {n}{side}"),
            None => format!("linha {}{side}, que não está mais no diff", note.anchor.line),
        };
        let excerpt: String = note.anchor.text.trim().chars().take(160).collect();
        out.push_str(&format!(
            "\n\n{}. {}, {place}\n> {excerpt}\n{}",
            i + 1,
            note.file,
            note.text.trim()
        ));
    }
    clean(&out)
}

// ---- editor ----

/// O número da linha no arquivo para abrir a partir da posição `at` do diff.
pub fn line_near(lines: &[DiffLine], at: usize) -> Option<u32> {
    let after = lines.iter().skip(at).find_map(|l| l.new);
    after.or_else(|| lines.iter().take(at).rev().find_map(|l| l.new))
}

pub fn first_change(lines: &[DiffLine]) -> Option<u32> {
    let at = lines.iter().position(|l| matches!(l.kind, LineKind::Added | LineKind::Removed))?;
    line_near(lines, at)
}

/// O caminho que o git deu, só se continuar dentro da pasta da tarefa.
pub fn inside(task_dir: &Path, relative: &str) -> Result<PathBuf> {
    let relative = Path::new(relative);
    if !relative.components().all(|c| matches!(c, Component::Normal(_))) {
        bail!("O caminho {} sai da pasta da tarefa.", relative.display());
    }
    let root = git::repo_root(task_dir).unwrap_or_else(|| task_dir.to_path_buf());
    let file = root
        .join(relative)
        .canonicalize()
        .map_err(|_| anyhow!("O arquivo {} não existe mais.", relative.display()))?;
    // Um link simbólico no repositório pode apontar para qualquer lugar.
    if !file.starts_with(task_dir.canonicalize()?) {
        bail!("O arquivo {} aponta para fora da pasta da tarefa.", relative.display());
    }
    Ok(file)
}

const GRAPHICAL: &[&str] = &[
    "code",
    "code-insiders",
    "cursor",
    "zed",
    "zeditor",
    "codium",
    "vscodium",
    "subl",
    "idea",
    "kate",
    "gedit",
    "gnome-text-editor",
    "mousepad",
    "xed",
    "pluma",
    "gvim",
];
const DETECTED: &[&str] = &["code", "cursor", "zed", "zeditor", "codium", "subl", "idea"];

/// `$VISUAL` e `$EDITOR` só valem se abrirem janela própria.
pub fn find_editor(preferred: &[Option<String>], path: &str) -> Option<(PathBuf, Vec<String>)> {
    for value in preferred.iter().flatten() {
        let mut parts = harness::split_args(value).into_iter();
        let Some(command) = parts.next() else { continue };
        let name = Path::new(&command).file_name().and_then(|n| n.to_str()).unwrap_or("");
        if GRAPHICAL.contains(&name) {
            if let Some(program) = harness::find_program(&command, path) {
                // `--wait` só faria o editor segurar um processo à toa.
                return Some((program, parts.filter(|a| a != "--wait" && a != "-w").collect()));
            }
        }
    }
    DETECTED.iter().find_map(|name| Some((harness::find_program(name, path)?, vec![])))
}

/// Cada editor diz a linha do seu jeito. `file` é sempre absoluto.
pub fn editor_args(program: &Path, file: &Path, line: Option<u32>) -> Vec<OsString> {
    let name = program.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let with_line = |line: u32| {
        let mut both = file.as_os_str().to_owned();
        both.push(format!(":{line}"));
        both
    };
    let Some(line) = line else { return vec![file.into()] };
    match name {
        "code" | "code-insiders" | "cursor" | "codium" | "vscodium" => {
            vec!["--goto".into(), with_line(line)]
        }
        "zed" | "zeditor" | "subl" => vec![with_line(line)],
        "idea" | "kate" => vec!["--line".into(), line.to_string().into(), file.into()],
        "gedit" | "gnome-text-editor" | "xed" | "pluma" | "gvim" => {
            vec![format!("+{line}").into(), file.into()]
        }
        _ => vec![file.into()],
    }
}

/// Abre o arquivo. `Ok(Some)` quando não há editor e o sistema deve abrir.
pub fn open_in_editor(
    task_dir: &Path,
    relative: &str,
    line: Option<u32>,
    preferred: &[Option<String>],
    path: &str,
) -> Result<Option<PathBuf>> {
    let file = inside(task_dir, relative)?;
    let Some((program, extra)) = find_editor(preferred, path) else {
        // Sem editor, o sistema decide pelo tipo; um atalho ou executável poderia rodar.
        use std::os::unix::fs::PermissionsExt;
        let runs = std::fs::metadata(&file)?.permissions().mode() & 0o111 != 0;
        if runs || file.extension().is_some_and(|e| e == "desktop") {
            bail!("Nenhum editor encontrado, e abrir {relative} pelo sistema poderia executá-lo.");
        }
        return Ok(Some(file));
    };
    let mut cmd = Command::new(&program);
    cmd.args(extra)
        .args(editor_args(&program, &file, line))
        .current_dir(task_dir)
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Fora do grupo do app: fechar o Enxame não fecha o editor.
        .process_group(0);
    let mut child = cmd.spawn().with_context(|| format!("não abri {}", program.display()))?;
    std::thread::spawn(move || child.wait());
    Ok(None)
}

#[cfg(test)]
mod tests;
