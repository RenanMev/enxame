//! Antes de retomar um fluxo, confere se a pasta, o git e os processos ainda são os que o
//! andamento gravado descreve. Só olha: não muda nada. Bloqueia; chame fora da thread da
//! interface.

use std::{collections::BTreeSet, path::Path};

use super::{
    engine::{Place, Run, State, StepRun, Work},
    model::{Kind, StepId},
    notice, work,
};
use crate::git;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// A pasta não existe mais.
    Gone,
    /// Outra branch, ou commits que este fluxo não esperava.
    Moved,
    /// Começou, ou ia começar, e ninguém sabe como acabou.
    Unknown,
    /// O processo da etapa sobreviveu ao app.
    Alive,
}

impl Trouble {
    pub fn label(self) -> &'static str {
        match self {
            Self::Gone => "Pasta não encontrada",
            Self::Moved => "Branch ou commit diferente",
            Self::Unknown => "Resultado desconhecido",
            Self::Alive => "Processo ainda aberto",
        }
    }

    /// A pessoa pode continuar mesmo assim. Sem pasta não há onde, e com o processo vivo
    /// haveria dois na mesma pasta.
    pub fn may_skip(self) -> bool {
        matches!(self, Self::Moved | Self::Unknown)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub step: StepId,
    pub trouble: Trouble,
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Check {
    pub pending: Vec<Pending>,
    /// Já têm o aviso gravado ou o terminal vivo: seguem sem outro pedido.
    pub keep: BTreeSet<StepId>,
}

/// `live`: as etapas cujo terminal continua aberto nesta sessão do app.
pub fn check(run: &Run, repo: &Path, live: &BTreeSet<StepId>) -> Check {
    let mut out = Check::default();
    for (&step, s) in &run.steps {
        if matches!(s.state, State::Idle | State::Done | State::Waiting) {
            continue;
        }
        let mut add = |trouble, why: String| out.pending.push(Pending { step, trouble, why });
        let Some(place) = run.ground(step) else {
            add(Trouble::Gone, "O andamento não diz em que pasta esta etapa trabalha.".into());
            continue;
        };
        if let Some(d) = s.dispatch.as_ref().filter(|_| !live.contains(&step)) {
            if let Some(p) = d.process.as_ref().filter(|p| p.alive()) {
                let why = format!(
                    "O programa que esta etapa abriu continua rodando (processo {}). Espere ele \
                     terminar ou encerre-o, e confira de novo.",
                    p.pid
                );
                add(Trouble::Alive, why);
            }
        }
        if !place.dir.is_dir() {
            let why = format!(
                "A pasta {} não existe mais. Devolva-a ao lugar e confira de novo, ou cancele o \
                 fluxo. Os commits continuam na branch {}.",
                place.dir.display(),
                place.branch
            );
            add(Trouble::Gone, why);
            continue;
        }
        if let Some(why) = work::off_branch(place) {
            add(Trouble::Moved, why);
        } else if let Some(why) = s.in_the_middle().then(|| moved(run, step, s, place)).flatten() {
            add(Trouble::Moved, why);
        }
        if !s.in_the_middle() {
            continue;
        }
        let kind = run.flow.step(step).map(|d| d.kind);
        let told = kind != Some(Kind::Command)
            && s.state != State::Preparing
            && notice::read(&place.dir, step, s.round).is_some();
        let open = live.contains(&step) && s.dispatch.as_ref().is_some_and(|d| d.sent);
        if told || open {
            out.keep.insert(step);
        } else if let Some(why) = unknown(run, step, s, place, repo) {
            add(Trouble::Unknown, why);
        }
    }
    out
}

/// Commits que ninguém esperava. Numa etapa que escreve, os feitos depois do envio são o
/// trabalho dela.
fn moved(run: &Run, step: StepId, s: &StepRun, place: &Place) -> Option<String> {
    let dispatch = s.dispatch.as_ref()?;
    let before = dispatch.head.as_deref()?;
    let dir = place.dir.display();
    let now = match git::head_commit(&place.dir) {
        Ok(now) if now == before => return None,
        Ok(now) => now,
        Err(e) => return Some(format!("Não consegui ler o commit de {dir}: {e:#}")),
    };
    let writes = match dispatch.work {
        Work::Agent => run.flow.step(step).is_some_and(|d| d.writes || d.kind == Kind::Join),
        Work::Merge => true,
        Work::Command | Work::Split => false,
    };
    if writes && git::has_commit(&place.dir, before) {
        return None;
    }
    let what = if writes {
        "e o commit em que a etapa começou não está mais nesta branch"
    } else {
        "e esta etapa não devia criar commits"
    };
    Some(format!(
        "A pasta {dir} estava no commit {} e agora está em {}, {what}.",
        short(before),
        short(&now)
    ))
}

fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// O que pode ter acontecido sem ficar registrado.
fn unknown(run: &Run, step: StepId, s: &StepRun, place: &Place, repo: &Path) -> Option<String> {
    if s.state == State::Preparing {
        let mut why = "O Enxame fechou enquanto criava a cópia deste caminho. Ao continuar, ele \
                       usa a que ficou pela metade ou cria outra."
            .to_string();
        let left = leftovers(run, step, place, repo);
        if !left.is_empty() {
            why.push_str(&format!(
                " Estas podem ter sobrado; confira antes de apagar: {}.",
                left.join(", ")
            ));
        }
        return Some(why);
    }
    let def = run.flow.step(step)?;
    if def.kind == Kind::Command {
        return Some(format!(
            "O comando `{}` pode ter começado, e não sei como terminou. Ao continuar, ele roda \
             de novo.",
            def.text.trim()
        ));
    }
    // Juntar pode repetir: o git reconhece o que já foi unido. E um registro antigo não diz
    // nada sobre o envio; o agente retoma como antes.
    let lost = s.dispatch.as_ref().is_some_and(|d| d.work == Work::Agent && !d.sent);
    lost.then(|| {
        "O Enxame fechou enquanto enviava o pedido, e não sei se o agente o recebeu. Confira a \
         pasta. Ao continuar, o pedido vai para uma conversa nova."
            .into()
    })
}

/// Cópias com o nome que este caminho receberia e que o andamento não conhece.
fn leftovers(run: &Run, step: StepId, from: &Place, repo: &Path) -> Vec<String> {
    let base = format!("enxame/{}", git::slug(&work::lane_title(from, &run.lane_of(step))));
    let ours = |branch: &str| {
        let rest = branch.strip_prefix(&base);
        let number = |r: &str| r.strip_prefix('-').is_some_and(|n| n.parse::<u32>().is_ok());
        rest.is_some_and(|r| r.is_empty() || number(r))
            && run.places.values().all(|p| p.branch != branch)
    };
    let trees = git::worktrees(repo).unwrap_or_default();
    trees.into_iter().filter(|(_, b)| ours(b)).map(|(dir, _)| dir.display().to_string()).collect()
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        os::unix::process::CommandExt as _,
        process::{Command, Stdio},
    };

    use super::*;
    use crate::{
        flow::{
            engine::{Event, Progress},
            model::{examples, ralph},
            notice::{Notice, Outcome},
            work::Site,
        },
        process::Process,
    };

    fn sh(dir: &Path, text: &str) {
        let ok = Command::new("sh").args(["-ec", text]).current_dir(dir).status().unwrap();
        assert!(ok.success(), "{text}");
    }

    struct Lab {
        _dir: tempfile::TempDir,
        site: Site,
        run: Run,
    }

    /// Um fluxo começado num repositório de verdade, com a primeira etapa já enviada.
    fn lab(flow: crate::flow::model::Flow) -> Lab {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        sh(
            &repo,
            "git init -q -b main; git config user.name t; git config user.email t@example.com;
             git config commit.gpgsign false; echo um > a; git add -A; git commit -qm i",
        );
        let site = Site { repo, setup: String::new(), approved: None, projects: vec![] };
        let base = git::head_commit(&site.repo).unwrap();
        let root = site.root("frete", &base, &git::Cancel::default()).unwrap();
        let mut run = Run::new(flow, "x".into(), root);
        run.start();
        Lab { _dir: dir, site, run }
    }

    impl Lab {
        fn dir(&self) -> &Path {
            &self.run.places[""].dir
        }

        /// O que o app faz ao enviar.
        fn send(&mut self, step: StepId, process: Option<Process>) {
            let head = git::head_commit(self.dir()).unwrap();
            self.run.note_head(step, Some(head));
            let round = self.run.round(step);
            self.run.on(Event::Sent { step, round, process });
        }

        fn done(&mut self, step: StepId) {
            let notice = Notice { outcome: Outcome::Ok, summary: "fiz".into() };
            let round = self.run.round(step);
            self.run.on(Event::Notice { step, round, notice, problem: None });
        }

        /// Fecha, reabre e confere.
        fn check(&self) -> Check {
            let mut run = Run::from_saved(&self.run.to_saved().unwrap()).unwrap();
            run.pause();
            let seen = check(&run, &self.site.repo, &BTreeSet::new());
            assert_eq!(run.progress, Progress::Paused);
            seen
        }

        fn troubles(&self) -> Vec<(StepId, Trouble)> {
            self.check().pending.iter().map(|p| (p.step, p.trouble)).collect()
        }
    }

    fn tested() -> crate::flow::model::Flow {
        let mut flow = ralph();
        flow.step_mut(3).unwrap().text = "sh teste.sh".into();
        flow
    }

    #[test]
    fn new_commits_of_the_step_are_progress() {
        let mut lab = lab(tested());
        lab.send(2, None);
        assert_eq!(lab.check(), Check::default());
        sh(lab.dir(), "echo dois > a; git commit -qam ii; echo solto > b");
        assert_eq!(lab.check(), Check::default());
    }

    #[test]
    fn rewritten_history_and_other_branches_stop_the_resume() {
        let mut lab = lab(tested());
        sh(lab.dir(), "echo dois > a; git commit -qam ii");
        lab.send(2, None);
        sh(lab.dir(), "git reset -q --hard HEAD~1; echo tres > a; git commit -qam iii");
        assert_eq!(lab.troubles(), [(2, Trouble::Moved)]);
        sh(lab.dir(), "git switch -q -c desvio");
        assert!(lab.check().pending[0].why.contains("outra branch (desvio)"));
        sh(lab.dir(), "git checkout -q --detach");
        assert!(lab.check().pending[0].why.contains("HEAD solto"));
    }

    #[test]
    fn a_step_that_does_not_write_accepts_no_commit() {
        let mut lab = lab(examples().remove(0));
        lab.send(2, None);
        lab.done(2);
        assert!(!lab.run.flow.step(3).unwrap().writes);
        lab.send(3, None);
        assert_eq!(lab.troubles(), []);
        sh(lab.dir(), "echo dois > a; git commit -qam ii");
        assert_eq!(lab.troubles(), [(3, Trouble::Moved)]);
    }

    #[test]
    fn a_missing_folder_cannot_be_skipped() {
        let mut lab = lab(tested());
        lab.send(2, None);
        std::fs::remove_dir_all(lab.dir()).unwrap();
        assert_eq!(lab.troubles(), [(2, Trouble::Gone)]);
        assert!(!Trouble::Gone.may_skip() && !Trouble::Alive.may_skip());
        // Também à espera da pessoa, porque a resposta dela usaria a pasta.
        let round = lab.run.round(2);
        lab.run.on(Event::Closed { step: 2, round });
        assert_eq!(lab.troubles(), [(2, Trouble::Gone)]);
    }

    #[test]
    fn a_command_without_a_result_is_unknown_even_when_confirmed() {
        let mut lab = lab(tested());
        lab.send(2, None);
        lab.done(2);
        assert_eq!(lab.troubles(), [(3, Trouble::Unknown)]);
        lab.send(3, None);
        assert_eq!(lab.troubles(), [(3, Trouble::Unknown)]);
        // Nesta sessão, com o terminal aberto, o resultado ainda vai chegar.
        let seen = check(&lab.run, &lab.site.repo, &BTreeSet::from([3]));
        assert_eq!(seen, Check { pending: vec![], keep: BTreeSet::from([3]) });
    }

    #[test]
    fn an_unconfirmed_message_is_unknown_and_an_old_record_is_not() {
        let mut lab = lab(tested());
        assert_eq!(lab.troubles(), [(2, Trouble::Unknown)]);
        lab.run.steps.get_mut(&2).unwrap().dispatch = None;
        assert_eq!(lab.troubles(), []);
        lab.done(2);
        lab.run.steps.get_mut(&3).unwrap().dispatch = None;
        assert_eq!(lab.troubles(), [(3, Trouble::Unknown)], "o comando pede confirmação");
    }

    #[test]
    fn a_notice_already_written_is_used_instead_of_repeating_the_work() {
        let mut lab = lab(tested());
        notice::prepare(lab.dir(), 2, 1).unwrap();
        let args = [lab.dir().to_str().unwrap(), "2", "1", "terminou", "fiz"].map(String::from);
        notice::run(&args).unwrap();
        assert_eq!(lab.check(), Check { pending: vec![], keep: BTreeSet::from([2]) });
        lab.run.pause();
        assert!(lab.run.resume(&lab.check().keep).is_empty());
        assert_eq!(lab.run.round(2), 1);
    }

    #[test]
    fn a_surviving_process_blocks_the_resume_until_it_ends() {
        let mut lab = lab(tested());
        let mut child = Command::new("sleep");
        child.arg("60").stdin(Stdio::null()).process_group(0);
        let mut child = child.spawn().unwrap();
        lab.send(2, Process::of(child.id()));
        assert_eq!(lab.troubles(), [(2, Trouble::Alive)]);
        let seen = check(&lab.run, &lab.site.repo, &BTreeSet::from([2]));
        assert!(seen.pending.is_empty(), "é a própria aba desta sessão");
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(lab.troubles(), []);
    }

    #[test]
    fn a_split_shows_the_copies_left_behind() {
        let lab = lab(examples().remove(2));
        let lanes = [(lab.run.lane_of(2), 2)];
        let made = lab.site.split(&lab.run.places[""], &lanes).unwrap();
        let left = made.values().next().unwrap().dir.display().to_string();
        let seen = lab.check().pending;
        assert_eq!(seen.len(), 2);
        assert!(seen.iter().all(|p| p.trouble == Trouble::Unknown));
        assert!(seen[0].why.contains(&left) && !seen[1].why.contains("sobrado"));
        assert!(Path::new(&left).exists(), "conferir não apaga");
    }

    #[test]
    fn an_interrupted_merge_can_be_repeated() {
        let mut lab = lab(examples().remove(2));
        let lanes: Vec<_> = [2, 3].map(|s| (lab.run.lane_of(s), s)).to_vec();
        let root = lab.run.places[""].clone();
        let places = lab.site.split(&root, &lanes).unwrap();
        lab.run.on(Event::Lanes { steps: vec![2, 3], places: places.clone() });
        for (step, name) in [(2, "b"), (3, "c")] {
            let dir = &lab.run.place(step).unwrap().dir;
            sh(dir, &format!("echo {name} > {name}; git add -A; git commit -qm {name}"));
            lab.done(step);
        }
        lab.run.note_head(4, Some(git::head_commit(&root.dir).unwrap()));
        let all: Vec<_> = places.into_iter().map(|(l, p)| (l, Some(p))).collect();
        // Uniu o primeiro caminho e caiu antes do segundo.
        assert_eq!(work::merge(4, 0, &root, &all[..1], 0), Event::Merged { step: 4 });
        assert_eq!(lab.check(), Check::default());
        assert_eq!(work::merge(4, 0, &root, &all, 0), Event::Merged { step: 4 });
        let places: BTreeMap<_, _> = all.into_iter().collect();
        assert_eq!(places.len(), 2);
        assert!(root.dir.join("b").exists() && root.dir.join("c").exists());
    }
}
