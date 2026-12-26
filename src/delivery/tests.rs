use std::os::unix::fs::PermissionsExt as _;

use super::*;

fn path() -> String {
    std::env::var("PATH").unwrap()
}

fn sh(dir: &Path, args: &[&str]) {
    let out = git_run(dir, args, &path(), QUICK).unwrap();
    assert!(out.ok, "{args:?}: {}", out.all());
}

fn script(file: &Path, body: &str) {
    std::fs::write(file, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Um repositório com `main` no remoto local e uma branch de tarefa.
fn repo() -> (tempfile::TempDir, PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    let (work, bare) = (dir.path().join("work"), dir.path().join("remote.git"));
    std::fs::create_dir(&work).unwrap();
    sh(dir.path(), &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
    sh(&work, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "t"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")]
    {
        sh(&work, &["config", k, v]);
    }
    std::fs::write(work.join("a.txt"), "um\n").unwrap();
    sh(&work, &["add", "-A"]);
    sh(&work, &["commit", "-qm", "inicial"]);
    sh(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    sh(&work, &["push", "-q", "-u", "origin", "main"]);
    let base = git::head_commit(&work).unwrap();
    sh(&work, &["switch", "-qc", "enxame/frete"]);
    (dir, work, base)
}

#[test]
fn commit_push_and_pull_request_follow_the_state() {
    let (dir, work, base) = repo();
    let at = || status(&work, Some(&base), &path()).unwrap();
    assert!(matches!(next(&at(), &PrLook::Unknown), Next::Idle(_)));

    std::fs::write(work.join("a.txt"), "dois\n").unwrap();
    std::fs::write(work.join("ção nova.txt"), "x\n").unwrap();
    let r = at();
    assert_eq!(
        r.pending,
        vec![
            Pending { code: 'M', path: "a.txt".into() },
            Pending { code: 'A', path: "ção nova.txt".into() },
        ]
    );
    assert_eq!(next(&r, &PrLook::Unknown), Next::Commit);

    commit(
        &work,
        "muda\n\ncorpo",
        "enxame/frete",
        &status(&work, None, &path()).unwrap().pending,
        &path(),
    )
    .unwrap();
    let nothing =
        commit(&work, "x", "enxame/frete", &status(&work, None, &path()).unwrap().pending, &path())
            .unwrap_err()
            .to_string();
    assert!(nothing.contains("Nada para commitar"), "{nothing}");
    let r = at();
    assert_eq!((r.unpushed, r.on_remote, r.ahead), (1, false, 1));
    assert_eq!(next(&r, &PrLook::Unknown), Next::Push);

    assert!(push(&work, "outra", &path()).unwrap_err().to_string().contains("mudou"));
    assert_eq!(push(&work, "enxame/frete", &path()).unwrap(), "origin/enxame/frete");
    let r = at();
    assert_eq!((r.unpushed, r.on_remote, r.on_default), (0, true, false));
    assert_eq!(next(&r, &PrLook::Unknown), Next::Checking);
    assert_eq!(next(&r, &PrLook::Absent), Next::OpenPr);
    let pr = |state: &str| Pr {
        url: "https://x/pull/1".into(),
        number: 1,
        state: state.into(),
        head: "x".into(),
    };
    assert_eq!(next(&r, &PrLook::Found(pr("OPEN"))), Next::ViewPr(pr("OPEN")));
    assert_eq!(next(&r, &PrLook::Found(pr("CLOSED"))), Next::OpenPr);
    assert_eq!(next(&r, &PrLook::Found(pr("MERGED"))), Next::OpenPr, "há commits depois do PR");
    let merged = Pr { head: r.head.clone(), ..pr("MERGED") };
    assert_eq!(next(&r, &PrLook::Found(merged.clone())), Next::ViewPr(merged));
    assert_eq!(suggest_pr(&work, &r, Some("Frete"), &path()).0, "muda");

    // O remoto andou: o push é recusado, e nada é forçado.
    let other = dir.path().join("other");
    sh(dir.path(), &["clone", "-q", "-b", "enxame/frete", "remote.git", "other"]);
    sh(&other, &["config", "user.name", "o"]);
    sh(&other, &["config", "user.email", "o@example.com"]);
    sh(&other, &["commit", "-qm", "deles", "--allow-empty"]);
    sh(&other, &["push", "-q"]);
    sh(&work, &["commit", "-qm", "meu", "--allow-empty"]);
    let refused = push(&work, "enxame/frete", &path()).unwrap_err().to_string();
    assert!(refused.contains("Push rejeitado"), "{refused}");
}

#[test]
fn explains_hooks_detached_head_and_missing_remote() {
    let (_dir, work, _) = repo();
    let hook = work.join(".git/hooks/pre-commit");
    script(&hook, "echo 'lint: faltou ponto e vírgula'; exit 1");
    std::fs::write(work.join("a.txt"), "dois\n").unwrap();
    let e =
        commit(&work, "x", "enxame/frete", &status(&work, None, &path()).unwrap().pending, &path())
            .unwrap_err()
            .to_string();
    assert!(e.contains("faltou ponto e vírgula"), "{e}");
    std::fs::remove_file(hook).unwrap();

    sh(&work, &["remote", "remove", "origin"]);
    commit(&work, "x", "enxame/frete", &status(&work, None, &path()).unwrap().pending, &path())
        .unwrap();
    let e = push(&work, "enxame/frete", &path()).unwrap_err().to_string();
    assert!(e.contains("não tem remoto"), "{e}");

    sh(&work, &["switch", "-q", "--detach"]);
    let r = status(&work, None, &path()).unwrap();
    assert_eq!(r.branch, None);
    assert!(matches!(next(&r, &PrLook::Unknown), Next::Idle(t) if t.contains("HEAD solto")));
    assert!(commit(
        &work,
        "x",
        "enxame/frete",
        &status(&work, None, &path()).unwrap().pending,
        &path()
    )
    .unwrap_err()
    .to_string()
    .contains("solto"));
}

#[test]
fn gh_is_called_with_separate_arguments_and_errors_are_explained() {
    let (dir, work, _) = repo();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let only = bin.to_str().unwrap();
    let e = find_pr(&work, "b", only).unwrap_err().to_string();
    assert!(e.contains("não está instalado"), "{e}");

    let gh = bin.join("gh");
    script(&gh, "echo 'To get started with GitHub CLI, please run:  gh auth login' >&2; exit 4");
    assert!(find_pr(&work, "b", only).unwrap_err().to_string().contains("não está logado"));

    script(&gh, "echo 'no pull requests found for branch \"b\"' >&2; exit 1");
    assert_eq!(find_pr(&work, "b", only).unwrap(), None);

    let log = dir.path().join("args");
    script(
        &gh,
        &format!(
            "printf '%s|' \"$@\" \"$GH_PROMPT_DISABLED\" \"$GIT_TERMINAL_PROMPT\" > '{}'; \
         echo aviso; echo https://github.com/a/b/pull/34",
            log.display()
        ),
    );
    let made =
        create_pr(&work, "um $(x); 'y'", "-corpo", "enxame/frete", Some("main"), only).unwrap();
    assert_eq!((made.number, made.url.as_str()), (34, "https://github.com/a/b/pull/34"));
    assert_eq!(
        std::fs::read_to_string(log).unwrap(),
        "pr|create|--title|um $(x); 'y'|--body|-corpo|--head|enxame/frete|--base|main|1|0|"
    );
}

#[test]
fn suggests_a_message_from_the_title_or_the_files() {
    let p = |code, path: &str| Pending { code, path: path.into() };
    assert_eq!(
        suggest_message(Some("corrigir frete"), &[p('M', "src/frete.rs")]),
        "Corrigir frete\n\n- altera src/frete.rs"
    );
    assert!(suggest_message(None, &[p('D', "a/velho.rs")]).starts_with("Remove velho.rs\n"));
    assert!(suggest_message(None, &[p('A', "a"), p('M', "b")]).starts_with("Atualiza a e b\n"));
    let many: Vec<Pending> = (0..13).map(|i| p('A', &format!("f{i}"))).collect();
    assert!(suggest_message(None, &many).ends_with("- e mais 3"));
}

fn diff(text: &str) -> Vec<DiffLine> {
    git::parse_diff(text)
}

#[test]
fn notes_follow_their_line_and_say_when_it_is_gone() {
    let before = diff("@@ -1,2 +1,2 @@\n a\n-velha\n+nova\n");
    assert_eq!(anchor(&before[0]), None);
    let added = anchor(&before[3]).unwrap();
    let removed = anchor(&before[2]).unwrap();
    assert_eq!((added.line, added.removed, removed.line, removed.removed), (2, false, 2, true));

    let after = diff("@@ -1,2 +1,4 @@\n+x\n+y\n a\n-velha\n+nova\n");
    let at = locate(&after, &added).unwrap();
    assert_eq!(after[at].new, Some(4));
    assert_eq!(locate(&diff("@@ -1 +1 @@\n+outra\n"), &added), None);

    let note =
        |id, anchor| Note { id, file: "src/a.rs".into(), anchor, text: "troque\x1b[201~".into() };
    let text = review_message(&[(note(1, added), Some(4)), (note(2, removed), None)]);
    assert!(text.contains("1. src/a.rs, linha 4\n> nova\ntroque[201~"), "{text}");
    assert!(text.contains("2. src/a.rs, linha 2 (linha removida), que não está mais no diff"));
    assert!(!text.contains('\x1b'));
}

#[test]
fn opens_only_files_inside_the_task() {
    let dir = tempfile::tempdir().unwrap();
    let task = dir.path().join("task");
    std::fs::create_dir_all(task.join("src")).unwrap();
    std::fs::write(task.join("src/a.rs"), "").unwrap();
    std::fs::write(dir.path().join("segredo"), "").unwrap();
    std::os::unix::fs::symlink(dir.path().join("segredo"), task.join("link")).unwrap();
    assert!(inside(&task, "src/a.rs").unwrap().ends_with("task/src/a.rs"));
    for bad in ["../segredo", "/etc/passwd", "link", "sumiu"] {
        assert!(inside(&task, bad).is_err(), "{bad}");
    }
}

#[test]
fn picks_a_graphical_editor_and_passes_the_line() {
    let dir = tempfile::tempdir().unwrap();
    let only = dir.path().to_str().unwrap();
    assert_eq!(find_editor(&[Some("vim".into())], only), None);
    script(&dir.path().join("vim"), "");
    script(&dir.path().join("subl"), "");
    let found = find_editor(&[Some("vim".into())], only).unwrap();
    assert!(found.0.ends_with("subl"));
    script(&dir.path().join("code"), "");
    let visual = [Some("code --wait -n".into())];
    assert_eq!(find_editor(&visual, only).unwrap().1, ["-n"]);

    let args = |p: &str, l| editor_args(Path::new(p), Path::new("/t/a.rs"), l);
    assert_eq!(args("/b/code", Some(3)), ["--goto", "/t/a.rs:3"]);
    assert_eq!(args("zed", Some(3)), ["/t/a.rs:3"]);
    assert_eq!(args("idea", Some(3)), ["--line", "3", "/t/a.rs"]);
    assert_eq!(args("code", None), ["/t/a.rs"]);
    assert_eq!(first_change(&diff("@@ -5,2 +5,1 @@\n a\n-b\n")), Some(5));
    assert_eq!(first_change(&diff("@@ -5 +5,2 @@\n a\n+b\n")), Some(6));
}
