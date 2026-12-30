//! O trabalho demorado dos fluxos: worktrees, junção e conferência. Bloqueia; chame
//! fora da thread da interface.

use std::{
    collections::{BTreeMap, BTreeSet},
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use anyhow::{bail, Context as _, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{
    engine::{Event, Place, Run, MERGE_FAILED, SETUP_FAILED},
    model::{lane_label, Kind, Lane, StepId},
};
use crate::{git, harness, process};

/// Instalar dependências pode demorar; travar para sempre, não.
const SETUP: Duration = Duration::from_secs(1800);

/// O que é preciso saber do projeto para criar cópias dele.
#[derive(Clone, Debug)]
pub struct Site {
    pub repo: PathBuf,
    pub setup: String,
    /// A receita que a pessoa revisou, como `digest` a resume.
    pub approved: Option<String>,
    /// As pastas de todos os projetos do app: uma porta sugerida não se repete entre eles.
    pub projects: Vec<PathBuf>,
}

/// Resume o que a pessoa aprovou: o projeto, de onde ele veio e o texto da receita. O que
/// os scripts chamados por ela fazem fica de fora.
pub fn digest(repo: &Path, origin: Option<&str>, setup: &str) -> String {
    let repo = crate::sys::canonicalize(repo).unwrap_or_else(|_| repo.into());
    let mut sum = Sha256::new();
    for part in [repo.as_os_str().as_encoded_bytes(), origin.unwrap_or("").as_bytes()] {
        // O tamanho na frente: duas divisões diferentes não dão o mesmo resumo.
        sum.update((part.len() as u64).to_le_bytes());
        sum.update(part);
    }
    sum.update(setup.trim().as_bytes());
    sum.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// As etapas de um preparo: cada linha que diz alguma coisa.
pub fn steps(setup: &str) -> impl Iterator<Item = &str> {
    setup.lines().map(str::trim).filter(|l| !l.is_empty())
}

/// O projeto tem um preparo que ninguém revisou, ou que mudou desde a revisão.
#[derive(Clone, Copy, Debug)]
pub struct Unapproved;

impl std::fmt::Display for Unapproved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "o preparo deste projeto ainda não foi aprovado, ou mudou. Revise e aprove em Novo \
             terminal, escolhendo um fluxo, no campo Preparo",
        )
    }
}

impl std::error::Error for Unapproved {}

/// O que se sabe de uma cópia de fluxo. Fica na pasta git dela: fora do `status`, e some
/// junto com o worktree.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    title: String,
    base: String,
    /// As etapas do preparo que já terminaram, na ordem.
    done: Vec<String>,
    /// Ninguém recebeu a cópia: outra tentativa igual continua nela.
    waiting: bool,
    /// Sobreviveu a uma falha e pode ter mudanças de alguém: o Enxame não a apaga mais.
    kept: bool,
    /// A porta sugerida para o servidor desta cópia.
    port: Option<u16>,
}

const RECORD: &str = "enxame-copia.json";

/// A pasta git de um worktree, lida do `.git` dele. `None` na pasta do projeto.
fn git_dir(dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join(".git")).ok()?;
    Some(dir.join(text.strip_prefix("gitdir: ")?.trim_end_matches('\n')))
}

fn record(dir: &Path) -> Option<Record> {
    serde_json::from_slice(&std::fs::read(git_dir(dir)?.join(RECORD)).ok()?).ok()
}

fn save(dir: &Path, record: &Record) -> Result<()> {
    let folder = git_dir(dir).context("a cópia não é um worktree")?;
    let temp = folder.join(format!("{RECORD}.novo"));
    std::fs::write(&temp, serde_json::to_vec(record)?)?;
    std::fs::rename(temp, folder.join(RECORD))?;
    Ok(())
}

/// A primeira porta sugerida.
const PORTS: u16 = 4100;

/// A porta sugerida à cópia; `None` fora de uma cópia de fluxo.
pub fn port_of(dir: &Path) -> Option<u16> {
    record(dir)?.port
}

/// Só abre e fecha a porta: não toca em quem a usa.
fn bindable(port: u16) -> bool {
    TcpListener::bind(("0.0.0.0", port)).is_ok()
        && !TcpListener::bind(("::1", port))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::AddrInUse)
}

/// O que se constata na porta de uma cópia.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Server {
    /// Ninguém escuta nela.
    Free,
    /// Quem escuta é um processo que está dentro da cópia.
    Active,
    /// Outro programa, ou um que não dá para identificar.
    Taken,
}

/// Só lê o `/proc`; nenhum processo recebe sinal nem conexão.
pub fn server(dir: &Path, port: u16) -> Server {
    let mut sockets = BTreeSet::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let text = std::fs::read_to_string(table).unwrap_or_default();
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (Some(local), Some(&"0A"), Some(inode)) =
                (fields.get(1), fields.get(3), fields.get(9))
            else {
                continue;
            };
            let number = local.rsplit_once(':').and_then(|(_, p)| u16::from_str_radix(p, 16).ok());
            if number == Some(port) {
                sockets.insert(PathBuf::from(format!("socket:[{inode}]")));
            }
        }
    }
    if sockets.is_empty() {
        // Sem o `/proc`, dá para saber que a porta está em uso, mas não por quem.
        let known = cfg!(target_os = "linux") || bindable(port);
        return if known { Server::Free } else { Server::Taken };
    }
    let dir = crate::sys::canonicalize(dir).unwrap_or_else(|_| dir.into());
    let ours = std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|process| {
        let process = process.path();
        std::fs::read_link(process.join("cwd")).is_ok_and(|cwd| cwd.starts_with(&dir))
            && std::fs::read_dir(process.join("fd"))
                .into_iter()
                .flatten()
                .flatten()
                .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|to| sockets.contains(&to)))
    });
    if ours {
        Server::Active
    } else {
        Server::Taken
    }
}

/// As cópias que estão sendo preparadas agora: duas tentativas não dividem a mesma.
static BUSY: parking_lot::Mutex<BTreeSet<PathBuf>> = parking_lot::Mutex::new(BTreeSet::new());

struct Claim(PathBuf);

impl Drop for Claim {
    fn drop(&mut self) {
        BUSY.lock().remove(&self.0);
    }
}

impl Site {
    /// A cópia que uma tentativa igual, do mesmo commit, deixou pelo caminho.
    fn pending(&self, title: &str, commit: &str) -> Option<(git::Worktree, Record, Claim)> {
        let mut busy = BUSY.lock();
        let entries = std::fs::read_dir(git::worktrees_of(&self.repo)).ok()?;
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for path in dirs.into_iter().filter(|d| !busy.contains(d)) {
            let Some(found) = record(&path) else { continue };
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            let branch = format!("enxame/{name}");
            if found.waiting
                && found.title == title
                && found.base == commit
                && git::current_branch(&path).as_ref() == Some(&branch)
            {
                busy.insert(path.clone());
                let claim = Claim(path.clone());
                let tree = git::Worktree { path, branch, base_commit: commit.into() };
                return Some((tree, found, claim));
            }
        }
        None
    }

    /// Dá à cópia a primeira porta livre que nenhuma outra cópia recebeu, neste projeto ou
    /// em outro, e que não seja a que ela já tinha.
    fn give_port(&self, dir: &Path, record: &mut Record) -> Result<u16> {
        // Duas criações ao mesmo tempo não podem ler a mesma lista.
        static GIVE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
        let _guard = GIVE.lock();
        let taken: BTreeSet<u16> = std::iter::once(&self.repo)
            .chain(&self.projects)
            // Um projeto sem cópias, ou cuja pasta sumiu, não ocupa porta nenhuma.
            .filter_map(|repo| std::fs::read_dir(git::worktrees_of(repo)).ok())
            .flat_map(|copies| copies.flatten())
            .filter(|e| e.path() != dir)
            .filter_map(|e| port_of(&e.path()))
            .chain(record.port)
            .collect();
        let port = (PORTS..=u16::MAX)
            .find(|p| !taken.contains(p) && bindable(*p))
            .context("não há porta livre para sugerir")?;
        record.port = Some(port);
        save(dir, record)?;
        Ok(port)
    }

    /// Troca a porta sugerida. Quem ocupa a antiga continua lá.
    pub fn change_port(&self, dir: &Path) -> Result<u16> {
        let mut found = record(dir).context("esta pasta não é uma cópia de fluxo")?;
        self.give_port(dir, &mut found)
    }

    /// Recusa uma receita sem aprovação antes de criar ou rodar qualquer coisa.
    fn allowed(&self) -> Result<()> {
        if self.setup.trim().is_empty() {
            return Ok(());
        }
        let now = digest(&self.repo, git::origin(&self.repo).as_deref(), &self.setup);
        if self.approved.as_ref() != Some(&now) {
            return Err(Unapproved.into());
        }
        Ok(())
    }

    /// Cria a cópia do tronco no commit que a pessoa conferiu e a prepara. Se o preparo
    /// falhar ou a pessoa cancelar, não deixa nada para trás.
    pub fn root(&self, title: &str, base: &str, cancel: &git::Cancel) -> Result<Place> {
        cancel.check()?;
        git::confirm_base(&self.repo, base)?;
        self.place_unless(title, base.into(), cancel)
    }

    /// Como `root`, mas sem conferência e a partir do último commit de outra pasta do projeto.
    pub fn root_from(&self, title: &str, dir: &Path) -> Result<Place> {
        self.place(title, git::head_commit(dir)?)
    }

    fn place(&self, title: &str, commit: String) -> Result<Place> {
        self.place_unless(title, commit, &git::Cancel::default())
    }

    fn place_unless(&self, title: &str, commit: String, cancel: &git::Cancel) -> Result<Place> {
        self.allowed()?;
        let (tree, mut record, _claim, new) = match self.pending(title, &commit) {
            Some((tree, record, claim)) => (tree, record, claim, false),
            None => {
                let tree = git::create_worktree_at(&self.repo, title, commit)?;
                BUSY.lock().insert(tree.path.clone());
                let claim = Claim(tree.path.clone());
                let base = tree.base_commit.clone();
                let record =
                    Record { title: title.into(), base, waiting: true, ..Record::default() };
                (tree, record, claim, true)
            }
        };
        let ready = save(&tree.path, &record)
            .and_then(|_| match record.port {
                Some(_) => Ok(()),
                None => self.give_port(&tree.path, &mut record).map(drop),
            })
            .and_then(|_| cancel.check())
            .and_then(|_| self.prepare(&tree.path, &mut record, cancel))
            .and_then(|_| cancel.check())
            .and_then(|_| {
                record.waiting = false;
                save(&tree.path, &record)
            });
        if let Err(e) = ready {
            // Quem desistiu não quer a cópia; uma falha a mantém para outra tentativa.
            if new && cancel.is_set() {
                git::undo_worktree(&self.repo, &tree.path, &tree.branch);
            } else {
                record.kept = true;
                save(&tree.path, &record).ok();
            }
            return Err(e);
        }
        Ok(Place { dir: tree.path, branch: tree.branch, base: tree.base_commit })
    }

    /// Roda as etapas que faltam, uma por vez, e anota cada uma que termina.
    fn prepare(&self, dir: &Path, record: &mut Record, cancel: &git::Cancel) -> Result<()> {
        let steps: Vec<&str> = steps(&self.setup).collect();
        // Uma receita mudada repete a partir da primeira linha diferente.
        let kept = record.done.iter().zip(&steps).take_while(|(a, b)| a == b).count();
        record.done.truncate(kept);
        if kept == steps.len() {
            return Ok(());
        }
        self.allowed()?;
        for (i, line) in steps.iter().enumerate().skip(kept) {
            cancel.check()?;
            let context = || {
                format!(
                    "o preparo falhou na etapa {} de {}: `{line}`\nPasta: {}\nA pasta foi \
                     mantida; ao tentar de novo, as etapas que já terminaram não se repetem.",
                    i + 1,
                    steps.len(),
                    dir.display()
                )
            };
            let mut cmd = Command::new(harness::shell());
            cmd.args(["-c", line])
                .current_dir(dir)
                .env("PATH", harness::login_path())
                .env("PROJETO", &self.repo);
            if let Some(port) = record.port {
                cmd.env("PORTA", port.to_string());
            }
            let out = process::run(cmd, SETUP).with_context(context)?;
            if !out.ok {
                bail!("{}\n{SETUP_FAILED} {}", context(), tail(&out.all(), 6));
            }
            record.done.push((*line).into());
            save(dir, record)?;
        }
        Ok(())
    }

    /// Um worktree por caminho. Se um falhar, os já criados são desfeitos; os que passaram
    /// por um preparo esperam a próxima tentativa.
    pub fn split(&self, from: &Place, lanes: &[(Lane, StepId)]) -> Result<BTreeMap<Lane, Place>> {
        let commit = git::head_commit(&from.dir)?;
        let mut made: BTreeMap<Lane, Place> = BTreeMap::new();
        for (lane, _) in lanes {
            match self.place(&lane_title(from, lane), commit.clone()) {
                Ok(place) => made.insert(lane.clone(), place),
                Err(e) => {
                    if steps(&self.setup).next().is_none() {
                        self.undo(made.values());
                    } else {
                        made.values().for_each(|place| keep(&place.dir));
                    }
                    return Err(e);
                }
            };
        }
        Ok(made)
    }

    /// Desfaz caminhos em que nenhum agente chegou a trabalhar. Uma cópia que já falhou
    /// uma vez fica: pode ter mudanças feitas à mão.
    pub fn undo<'a>(&self, places: impl IntoIterator<Item = &'a Place>) {
        for place in places {
            if record(&place.dir).is_some_and(|r| r.kept) {
                keep(&place.dir);
            } else {
                git::undo_worktree(&self.repo, &place.dir, &place.branch);
            }
        }
    }

    /// Apaga as pastas; as branches ficam. Uma pasta com trabalho sem commit também fica.
    pub fn discard(&self, places: &[Place]) -> Vec<PathBuf> {
        places
            .iter()
            .filter(|p| git::remove_worktree(&self.repo, &p.dir, false).is_err())
            .map(|p| p.dir.clone())
            .collect()
    }
}

/// O nome da cópia de um caminho, de onde saem a pasta e a branch.
pub(super) fn lane_title(from: &Place, lane: &str) -> String {
    let number = lane.rsplit('.').next().unwrap_or("1");
    format!("{} caminho {number}", from.branch.trim_start_matches("enxame/"))
}

/// Devolve a cópia à espera: a próxima tentativa igual a aproveita.
fn keep(dir: &Path) {
    let Some(mut found) = record(dir) else { return };
    (found.waiting, found.kept) = (true, true);
    if let Err(e) = save(dir, &found) {
        eprintln!("enxame: não anotei a cópia em {}: {e:#}", dir.display());
    }
}

/// Une os caminhos em ordem, a partir de `skip`, até o fim ou o primeiro conflito.
pub fn merge(
    step: StepId,
    round: u32,
    into: &Place,
    lanes: &[(Lane, Option<Place>)],
    skip: usize,
) -> Event {
    let places = lanes.iter().skip(skip).filter_map(|(_, p)| p.as_ref()).filter(|p| p.dir.exists());
    if let Some(why) = std::iter::once(into).chain(places).find_map(off_branch) {
        return Event::Failed { step, round, why };
    }
    for (i, (lane, place)) in lanes.iter().enumerate().skip(skip) {
        // Um caminho sem etapas não tem nada a unir.
        let Some(place) = place else { continue };
        let message = format!("Junta o {} ({})", lane_label(lane), place.branch);
        match git::merge(&into.dir, &place.branch, &message) {
            Ok(files) if files.is_empty() => {}
            Ok(files) => return Event::Conflict { step, merged: i, files },
            Err(e) => return Event::Failed { step, round, why: format!("{MERGE_FAILED} {e:#}") },
        }
    }
    Event::Merged { step }
}

/// O fluxo junta a branch do caminho: commits feitos em outra ficariam de fora.
pub(super) fn off_branch(place: &Place) -> Option<String> {
    let now = git::current_branch(&place.dir);
    if now.as_ref() == Some(&place.branch) {
        return None;
    }
    Some(format!(
        "A pasta {} está em {}, e o fluxo espera a branch {}. Leve os commits para ela e volte.",
        place.dir.display(),
        now.map_or("HEAD solto".into(), |b| format!("outra branch ({b})")),
        place.branch
    ))
}

/// O que impede aceitar o aviso de um agente.
pub fn problem(run: &Run, step: StepId) -> Result<Option<String>> {
    let (Some(def), Some(place)) = (run.flow.step(step), run.place(step)) else { return Ok(None) };
    if let Some(why) = off_branch(place) {
        return Ok(Some(format!("Seu aviso não foi aceito. {why} Depois avise de novo.")));
    }
    let state = run.steps.get(&step);
    if let Some(s) = state.filter(|s| def.kind == Kind::Join && s.resolving) {
        let branch = s.arrived.keys().nth(s.merged).and_then(|l| run.places.get(l));
        if let Some(branch) = branch {
            if let Some(problem) = git::merge_problem(&place.dir, &branch.branch)? {
                return Ok(Some(problem));
            }
        }
    }
    let lost = git::uncommitted_count(&place.dir)?;
    if lost == 0 {
        return Ok(None);
    }
    let files = if lost == 1 { "1 arquivo".into() } else { format!("{lost} arquivos") };
    Ok(Some(if def.writes || def.kind == Kind::Join {
        format!(
            "Seu aviso não foi aceito: há {files} sem commit no worktree. Faça commit do que faz \
             parte da tarefa, descarte o resto e avise de novo."
        )
    } else {
        format!(
            "Seu aviso não foi aceito: há {files} com mudanças sem commit, e esta etapa não deve \
             mudar o projeto. Desfaça o que você mudou e avise de novo."
        )
    }))
}

/// As últimas linhas com algum texto.
pub fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{
        engine::{Action, Cause, Choice, Progress},
        model::{examples, ralph, Exit},
        notice::{self, Notice, Outcome},
    };

    fn sh(dir: &Path, text: &str) {
        let ok = Command::new("sh").args(["-ec", text]).current_dir(dir).status().unwrap();
        assert!(ok.success(), "{text}");
    }

    fn site(setup: &str) -> (tempfile::TempDir, Site) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        sh(
            &repo,
            "git init -q -b main; git config user.name t; git config user.email t@example.com;
                   git config commit.gpgsign false; echo .env > .gitignore; echo um > a; git add -A;
                   git commit -qm i; echo segredo > .env",
        );
        let projects = vec![];
        let mut site = Site { repo, setup: String::new(), approved: None, projects };
        approve(&mut site, setup);
        (dir, site)
    }

    /// Troca a receita e a aprova, como a pessoa faria na janela.
    fn approve(site: &mut Site, setup: &str) {
        site.setup = setup.into();
        site.approved = Some(digest(&site.repo, git::origin(&site.repo).as_deref(), setup));
    }

    fn go() -> git::Cancel {
        git::Cancel::default()
    }

    fn head(site: &Site) -> String {
        git::head_commit(&site.repo).unwrap()
    }

    #[test]
    fn a_flow_only_starts_from_the_confirmed_commit() {
        let (_dir, site) = site("");
        let seen = head(&site);
        sh(&site.repo, "echo dois > a; git commit -qam ii");
        assert!(site.root("frete", &seen, &go()).unwrap_err().is::<git::BaseMoved>());
        assert!(!site.repo.join(".enxame").exists());
        sh(&site.repo, "! git rev-parse -q --verify enxame/frete");
        let place = site.root("frete", &head(&site), &go()).unwrap();
        assert_eq!(git::head_commit(&place.dir).unwrap(), head(&site));
    }

    #[test]
    fn each_copy_is_offered_its_own_port_and_an_occupied_one_is_left_alone() {
        let (dir, mut site) = site("");
        let log = dir.path().join("porta");
        // Alguém já está na primeira porta que seria sugerida.
        let other = (PORTS..).find_map(|p| TcpListener::bind(("0.0.0.0", p)).ok()).unwrap();
        let busy = other.local_addr().unwrap().port();
        approve(&mut site, &format!("echo \"$PORTA\" >> '{}'", log.display()));
        let one = site.root("frete", &head(&site), &go()).unwrap();
        let two = site.root("carrinho", &head(&site), &go()).unwrap();
        let (first, second) = (port_of(&one.dir).unwrap(), port_of(&two.dir).unwrap());
        assert!(first != second && first != busy && second != busy);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), format!("{first}\n{second}\n"));
        assert_eq!(port_of(&site.repo), None);

        let new = site.change_port(&one.dir).unwrap();
        assert!(new != first && new != second && new != busy);
        assert_eq!(port_of(&one.dir), Some(new));
        let client = std::net::TcpStream::connect(("127.0.0.1", busy)).unwrap();
        assert!(other.accept().is_ok(), "quem ocupava a porta continua atendendo");
        drop(client);
    }

    #[test]
    fn copies_of_different_projects_are_offered_different_ports() {
        let (_one, mut shop) = site("");
        let (_two, mut blog) = site("");
        let known = vec![shop.repo.clone(), blog.repo.clone(), "/nao/existe".into()];
        (shop.projects, blog.projects) = (known.clone(), known);
        let first = shop.root("frete", &head(&shop), &go()).unwrap();
        let second = blog.root("post", &head(&blog), &go()).unwrap();
        let taken = port_of(&first.dir).unwrap();
        assert_ne!(port_of(&second.dir).unwrap(), taken);
        // Na troca também: nem a do outro projeto, nem a que já tinha.
        let old = port_of(&second.dir).unwrap();
        let new = blog.change_port(&second.dir).unwrap();
        assert!(new != taken && new != old);
    }

    #[test]
    fn a_server_is_only_active_when_a_process_of_the_copy_is_listening() {
        let (_dir, site) = site("");
        let copy = site.root("frete", &head(&site), &go()).unwrap().dir;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        // O teste escuta, mas está fora da cópia.
        assert_eq!(server(&copy, port), Server::Taken);
        let socket = std::os::fd::OwnedFd::from(listener.try_clone().unwrap());
        let mut child =
            Command::new("sleep").arg("30").current_dir(&copy).stdin(socket).spawn().unwrap();
        let seen = server(&copy, port);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(seen, Server::Active);
        drop(listener);
        // Um programa que outro teste está abrindo segura uma cópia da porta por um instante.
        let limit = std::time::Instant::now() + Duration::from_secs(10);
        while server(&copy, port) != Server::Free {
            assert!(std::time::Instant::now() < limit, "a porta continua ocupada");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn cancelling_during_the_setup_undoes_the_copy() {
        let (dir, site) = site("touch ../../../pronto; sleep 0.3");
        let state = "git status --porcelain; git worktree list; git branch --list";
        let read = || {
            let out = Command::new("sh").args(["-c", state]).current_dir(&site.repo).output();
            String::from_utf8(out.unwrap().stdout).unwrap()
        };
        let (before, base) = (read(), head(&site));
        let cancel = git::Cancel::default();
        std::thread::scope(|scope| {
            let job = scope.spawn(|| site.root("frete", &base, &cancel));
            while !dir.path().join("pronto").exists() && !job.is_finished() {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(!job.is_finished(), "o preparo ainda devia estar rodando");
            cancel.set();
            assert!(job.join().unwrap().is_err());
        });
        assert_eq!(read(), before);
        assert!(!site.repo.join(".enxame/frete").exists());
    }

    #[test]
    fn each_copy_is_prepared_or_kept() {
        let (_dir, mut site) = site("cp \"$PROJETO/.env\" .");
        let root = site.root("frete", &head(&site), &go()).unwrap();
        assert!(root.dir.join(".env").exists());
        approve(&mut site, "echo sem rede; exit 3");
        let error = format!("{:#}", site.root("outro", &head(&site), &go()).unwrap_err());
        assert!(error.contains("sem rede") && error.contains("etapa 1 de 1"), "{error}");
        assert!(site.repo.join(".enxame/outro/a").exists());
        // O que o preparo escreveu aparece na hora, mas não vai para o banco com a etapa.
        approve(&mut site, "echo SEG$((40 + 2)); exit 3");
        let error = format!("{:#}", site.root("mais", &head(&site), &go()).unwrap_err());
        let saved = super::super::engine::without_output(&error);
        assert!(error.contains("SEG42") && !saved.contains("SEG42"), "{saved}");
        assert!(saved.contains("etapa 1 de 1") && saved.contains(".enxame/mais"), "{saved}");
    }

    #[test]
    fn a_failed_step_is_retried_without_repeating_the_finished_ones() {
        let (dir, mut site) = site("");
        let (log, fixed) = (dir.path().join("ordem"), dir.path().join("consertado"));
        let echo = |n: u8| format!("echo {n} >> '{}'", log.display());
        let second = format!("{}; test -e '{}'", echo(2), fixed.display());
        let recipe = format!("{}\n\n{second}\n{}", echo(1), echo(3));
        approve(&mut site, &recipe);
        let ran = || std::fs::read_to_string(&log).unwrap().replace('\n', "");

        let error = format!("{:#}", site.root("frete", &head(&site), &go()).unwrap_err());
        let copy = site.repo.join(".enxame/frete");
        for part in ["etapa 2 de 3", "test -e", copy.to_str().unwrap()] {
            assert!(error.contains(part), "{error}");
        }
        assert_eq!(ran(), "12");
        std::fs::write(copy.join("a"), "mexido\n").unwrap();
        std::fs::write(copy.join("solto"), "novo\n").unwrap();

        // O app reabre: tudo o que ele sabe está no disco.
        std::fs::write(&fixed, "").unwrap();
        let again = Site { ..site.clone() };
        let place = again.root("frete", &head(&site), &go()).unwrap();
        assert_eq!((place.dir.as_path(), ran().as_str()), (copy.as_path(), "1223"));
        assert_eq!(std::fs::read_to_string(copy.join("a")).unwrap(), "mexido\n");
        assert_eq!(std::fs::read_to_string(copy.join("solto")).unwrap(), "novo\n");
        // Desistir depois disso não apaga o que foi mexido à mão.
        again.undo([&place]);
        assert!(copy.join("solto").exists());
        assert_eq!(again.root("frete", &head(&site), &go()).unwrap().dir, copy);
        assert_eq!(ran(), "1223", "nada a repetir");
        // Entregue a cópia, o mesmo título abre outra.
        assert_ne!(again.root("frete", &head(&site), &go()).unwrap().dir, copy);
    }

    #[test]
    fn a_changed_recipe_is_reviewed_and_resumes_at_the_first_new_line() {
        let (dir, mut site) = site("");
        let log = dir.path().join("ordem");
        let echo = |n: u8| format!("echo {n} >> '{}'", log.display());
        approve(&mut site, &format!("{}\nexit 1", echo(1)));
        assert!(site.root("frete", &head(&site), &go()).is_err());
        site.setup = format!("{}\n{}", echo(1), echo(2));
        assert!(site.root("frete", &head(&site), &go()).unwrap_err().is::<Unapproved>());
        let recipe = site.setup.clone();
        approve(&mut site, &recipe);
        let place = site.root("frete", &head(&site), &go()).unwrap();
        assert_eq!(place.dir, site.repo.join(".enxame/frete"));
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "1\n2\n");
    }

    #[test]
    fn a_retried_split_keeps_the_paths_that_were_ready() {
        let (dir, mut site) = site("");
        let root = site.root("frete", &head(&site), &go()).unwrap();
        let log = dir.path().join("ordem");
        // Falha só na segunda cópia, e uma vez só.
        let recipe = format!(
            "basename \"$PWD\" >> '{0}'\ncase \"$PWD\" in *-2) test -e '{0}.ok';; esac",
            log.display()
        );
        approve(&mut site, &recipe);
        let lanes = [("1.1".to_string(), 2), ("1.2".to_string(), 3)];
        assert!(site.split(&root, &lanes).is_err());
        std::fs::write(format!("{}.ok", log.display()), "").unwrap();
        let places = site.split(&root, &lanes).unwrap();
        assert_eq!(places.len(), 2);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "frete-caminho-1\nfrete-caminho-2\n");
    }

    #[test]
    fn a_setup_only_runs_after_the_person_approves_that_text_from_that_origin() {
        let (dir, mut site) = site("");
        let log = dir.path().join("ordem");
        let recipe = format!("echo um >> '{}'", log.display());
        let ran = || std::fs::read_to_string(&log).unwrap_or_default();
        let refused = |site: &Site| {
            assert!(site.root("frete", &head(site), &go()).unwrap_err().is::<Unapproved>());
            assert!(!site.repo.join(".enxame").join("frete").exists());
        };
        site.setup = recipe.clone();
        refused(&site);
        assert_eq!(ran(), "");

        approve(&mut site, &recipe);
        site.root("frete", &head(&site), &go()).unwrap();
        assert_eq!(ran(), "um\n");

        // Receita alterada.
        site.setup = format!("{recipe}; echo dois");
        assert!(site.root("outro", &head(&site), &go()).unwrap_err().is::<Unapproved>());
        // A mesma receita, de outra origem.
        site.setup = recipe.clone();
        sh(&site.repo, "git remote add origin https://example.com/outro.git");
        assert!(site.root("outro", &head(&site), &go()).unwrap_err().is::<Unapproved>());
        assert_eq!(ran(), "um\n");
        let other = digest(dir.path(), None, &recipe);
        assert_ne!(other, digest(&site.repo, None, &recipe), "cada projeto tem a sua");
    }

    /// Do pedido ao fim com git de verdade; no lugar dos agentes, comandos de shell.
    #[test]
    fn two_lanes_conflict_and_still_end_together() {
        let (_dir, site) = site("");
        let root = site.root("frete", &head(&site), &go()).unwrap();
        let mut run = Run::new(examples().remove(2), "x".into(), root.clone());
        run.start();
        let lanes: Vec<_> = [2, 3].map(|s| (run.lane_of(s), s)).to_vec();
        let places = site.split(&root, &lanes).unwrap();
        assert_eq!(places[&lanes[1].0].branch, "enxame/frete-caminho-2");
        run.on(Event::Lanes { steps: vec![2, 3], places });

        let ok = Notice { outcome: Outcome::Ok, summary: "fiz".into() };
        let tell = |run: &mut Run, step: StepId| {
            let round = run.steps[&step].round;
            let problem = problem(run, step).unwrap();
            run.on(Event::Notice { step, round, notice: ok.clone(), problem })
        };
        for (step, word) in [(2, "api"), (3, "tela")] {
            let dir = run.place(step).unwrap().dir.clone();
            notice::prepare(&dir, step, 1).unwrap();
            sh(&dir, &format!("echo {word} > a"));
            assert!(problem(&run, step).unwrap().unwrap().contains("1 arquivo sem commit"));
            sh(&dir, &format!("git add -A; git commit -qm {word}"));
            assert_eq!(problem(&run, step).unwrap(), None, "o comando de aviso não conta");
            sh(&dir, "git switch -q -c desvio-$$");
            assert!(problem(&run, step).unwrap().unwrap().contains("outra branch"));
            sh(&dir, "git switch -q -");
            tell(&mut run, step);
        }

        let places = run.places.clone();
        let all: Vec<_> = lanes.iter().map(|(l, _)| (l.clone(), places.get(l).cloned())).collect();
        let event = merge(4, 0, &root, &all, 0);
        assert_eq!(event, Event::Conflict { step: 4, merged: 1, files: vec!["a".into()] });
        run.on(event);
        assert!(problem(&run, 4).unwrap().unwrap().contains("conflito em: a"));
        sh(&root.dir, "echo api e tela > a; git add -A; git commit -qm uniu");
        tell(&mut run, 4);
        let end = merge(4, 0, &root, &all, 2);
        assert_eq!(end, Event::Merged { step: 4 });
        run.on(end);

        let gone: Vec<Place> = all.into_iter().filter_map(|(_, p)| p).collect();
        assert!(site.discard(&gone).is_empty());
        assert!(!gone[0].dir.exists() && root.dir.exists());
        sh(&site.repo, "git rev-parse -q --verify enxame/frete-caminho-1 >/dev/null");
        assert_eq!(std::fs::read_to_string(root.dir.join("a")).unwrap(), "api e tela\n");
        assert_eq!(run.flow.step(4).unwrap().targets(Exit::Next), [5]);
    }

    /// Leva um Ralph até ele parar, sem agente pago: git, aviso e teste são de verdade, e no
    /// lugar do agente roda `work`, que recebe em $N quantas vezes já foi chamado.
    fn play_ralph(run: &mut Run, work: &str) -> usize {
        let mut asked = 0;
        let mut todo = run.start();
        while let Some(action) = todo.pop() {
            match action {
                Action::Ask { step, round, .. } => {
                    asked += 1;
                    let dir = run.place(step).unwrap().dir.clone();
                    notice::prepare(&dir, step, round).unwrap();
                    sh(&dir, &format!("N={asked}; {work}"));
                    let (step_text, round_text) = (step.to_string(), round.to_string());
                    let args = [dir.to_str().unwrap(), &step_text, &round_text, "terminou", "fiz"];
                    notice::run(&args.map(String::from)).unwrap();
                    let notice = notice::read(&dir, step, round).unwrap();
                    let problem = problem(run, step).unwrap();
                    todo.extend(run.on(Event::Notice { step, round, notice, problem }));
                }
                Action::Command { step, round } => {
                    let text = &run.flow.step(step).unwrap().text;
                    let mut cmd = Command::new("sh");
                    let out =
                        cmd.args(["-c", text]).current_dir(&run.place(step).unwrap().dir).output();
                    let out = out.unwrap();
                    let code = out.status.code().unwrap();
                    let output = String::from_utf8_lossy(&out.stdout).into();
                    todo.extend(run.on(Event::Command { step, round, code, output }));
                }
                Action::Call { .. } | Action::Finish => {}
                other => panic!("{other:?}"),
            }
        }
        asked
    }

    fn ralph_run(site: &Site, attempts: u32) -> Run {
        let mut flow = ralph();
        flow.attempts = Some(attempts);
        flow.step_mut(3).unwrap().text = "echo leu $(cat a); grep -qx 2 a".into();
        assert_eq!(flow.refuses("deixe 2 em a"), None);
        Run::new(flow, "deixe 2 em a".into(), site.root("frete", &head(site), &go()).unwrap())
    }

    fn commits(run: &Run) -> String {
        let place = run.place(2).unwrap();
        let mut cmd = Command::new("git");
        cmd.args(["rev-list", "--count", &format!("{}..HEAD", place.base)]);
        let out = cmd.current_dir(&place.dir).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().into()
    }

    const WRITE_N: &str = "echo $N > a; git commit -qam \"tentativa $N\"";

    #[test]
    fn a_ralph_fails_once_fixes_it_and_stops() {
        let (_dir, site) = site("");
        let mut run = ralph_run(&site, 3);
        assert_eq!(play_ralph(&mut run, WRITE_N), 2);
        assert_eq!((run.progress, run.attempt()), (Progress::Finished, Some((2, 3))));
        assert!(run.steps[&2].received.contains("leu 1"), "o agente viu a saída do teste");
        assert_eq!(commits(&run), "2");
    }

    #[test]
    fn a_ralph_with_one_attempt_stops_and_keeps_the_work() {
        let (_dir, site) = site("");
        let mut run = ralph_run(&site, 1);
        assert_eq!(play_ralph(&mut run, WRITE_N), 1);
        assert_eq!(run.progress, Progress::Running, "parado, à espera da pessoa");
        let (step, need) = run.needs().next().unwrap();
        assert_eq!((step, &need.choices[..]), (3, &[Choice::Open, Choice::Retry][..]));
        assert!(need.why.contains("leu 1"));
        assert_eq!(commits(&run), "1");
        assert_eq!(std::fs::read_to_string(run.place(2).unwrap().dir.join("a")).unwrap(), "1\n");
    }

    #[test]
    fn a_ralph_that_repeats_the_same_failure_stops_early() {
        let (_dir, site) = site("");
        let mut run = ralph_run(&site, 5);
        run.flow.step_mut(3).unwrap().text = "date +%H:%M:%S.%N; echo frete errado; exit 1".into();
        assert_eq!(play_ralph(&mut run, WRITE_N), 2);
        assert_eq!(run.needs().next().unwrap().1.cause, Some(Cause::Repeated));
        assert_eq!(commits(&run), "2");
    }

    #[test]
    fn a_ralph_without_the_test_command_calls_the_agent_once() {
        let (_dir, site) = site("");
        let mut run = ralph_run(&site, 5);
        run.flow.step_mut(3).unwrap().text = "comando-que-nao-existe-xyz".into();
        assert_eq!(play_ralph(&mut run, WRITE_N), 1);
        assert_eq!(run.needs().next().unwrap().1.cause, Some(Cause::Environment));
        assert_eq!((run.attempt(), commits(&run).as_str()), (Some((1, 5)), "1"));
    }

    #[test]
    fn cancelling_keeps_the_commits_and_the_loose_files() {
        let (_dir, site) = site("");
        let mut run = ralph_run(&site, 5);
        run.flow.step_mut(3).unwrap().text = "exit 1".into();
        assert_eq!(play_ralph(&mut run, WRITE_N), 2);
        let place = run.place(2).unwrap().clone();
        sh(&place.dir, "echo pela metade > a; echo novo > solto");
        let head = git::head_commit(&place.dir).unwrap();

        assert!(run.cancel());
        let event =
            Event::Choose { step: 3, choice: Choice::Hypothesis, text: "outra ideia".into() };
        assert!(run.on(event).is_empty());
        assert_eq!(git::head_commit(&place.dir).unwrap(), head);
        assert_eq!(commits(&run), "2");
        assert_eq!(std::fs::read_to_string(place.dir.join("a")).unwrap(), "pela metade\n");
        assert_eq!(std::fs::read_to_string(place.dir.join("solto")).unwrap(), "novo\n");
        assert_eq!(git::current_branch(&place.dir), Some(place.branch));
    }

    #[test]
    fn work_without_commit_is_never_thrown_away() {
        let (_dir, site) = site("");
        let root = site.root("frete", &head(&site), &go()).unwrap();
        std::fs::write(root.dir.join("novo"), "x").unwrap();
        assert_eq!(site.discard(&[root.clone()]), [root.dir.clone()]);
        assert!(root.dir.join("novo").exists());
    }

    #[test]
    fn tails() {
        assert_eq!(tail("a\n\nb  \nc\n\n", 2), "b\nc");
        assert_eq!(tail("", 2), "");
    }
}
