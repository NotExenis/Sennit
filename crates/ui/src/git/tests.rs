//! Tests for `git.rs`, run against real throwaway repositories (and bare repositories that
//! stand in for a remote) in the temp folder. Skipped quietly if `git` is not installed.
use super::*;

fn repo(tag: &str) -> Option<PathBuf> {
    Command::new("git").arg("--version").output().ok()?;
    let d = std::env::temp_dir().join(format!("sennit-git-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).ok()?;
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "t"],
        &["config", "commit.gpgsign", "false"],
        // Windows runners convert line endings; the tests compare exact text.
        &["config", "core.autocrlf", "false"],
    ] {
        run(&d, args).ok()?;
    }
    let d = d.canonicalize().ok()?;
    // Windows gives `\\?\C:\...`, while git reports `C:/...`: compare like with like.
    let text = d.to_string_lossy();
    Some(match text.strip_prefix(r"\\?\") {
        Some(plain) => PathBuf::from(plain),
        None => d,
    })
}

/// A bare repository standing in for the remote, and a clone of it with one commit.
fn with_remote(tag: &str) -> Option<(PathBuf, PathBuf)> {
    let work = repo(&format!("{tag}-work"))?;
    let bare = std::env::temp_dir().join(format!("sennit-git-{tag}-bare-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bare);
    Command::new("git")
        .args(["init", "-q", "--bare"])
        .arg(&bare)
        .output()
        .ok()?;
    run(&work, &["remote", "add", "origin", &bare.to_string_lossy()]).ok()?;
    std::fs::write(work.join("a.txt"), "one\n").ok()?;
    stage(&work, &["a.txt".into()]).ok()?;
    commit(&work, "init").ok()?;
    Some((work, bare))
}

fn commit_file(d: &Path, name: &str, content: &str, msg: &str) {
    std::fs::write(d.join(name), content).unwrap();
    stage(d, &[name.into()]).unwrap();
    commit(d, msg).unwrap();
}

fn cleanup(paths: &[&Path]) {
    for p in paths {
        let _ = std::fs::remove_dir_all(p);
    }
}

// ---- status parsing ---------------------------------------------------------------------

#[test]
fn parses_branch_counts_and_files() {
    let root = Path::new("/r");
    let out = "## main...origin/main [ahead 2, behind 1]\0 M src/a.rs\0A  new.txt\0?? docs/\0R  b.rs\0a.rs\0 D gone.rs\0UU both.rs\0";
    let st = parse_status(root, out);
    assert_eq!((st.branch.as_str(), st.ahead, st.behind), ("main", 2, 1));
    assert_eq!(st.upstream.as_deref(), Some("origin/main"));
    assert_eq!(st.files[Path::new("/r/src/a.rs")], FileState::Modified);
    assert_eq!(st.files[Path::new("/r/new.txt")], FileState::Added);
    assert_eq!(st.files[Path::new("/r/docs")], FileState::Untracked);
    assert_eq!(st.files[Path::new("/r/b.rs")], FileState::Added);
    assert!(!st.files.contains_key(Path::new("/r/a.rs")));
    assert_eq!(st.files[Path::new("/r/gone.rs")], FileState::Deleted);
    assert_eq!(st.files[Path::new("/r/both.rs")], FileState::Conflicted);
    assert!(st.dir_has_changes(Path::new("/r/src")));
    assert!(!st.dir_has_changes(Path::new("/r/other")));
    assert_eq!(
        st.state_of(Path::new("/r/docs/x/y.md")),
        Some(FileState::Untracked)
    );
    assert_eq!(st.change_count(), 6);
}

#[test]
fn branch_without_upstream_or_commits() {
    let mut st = GitStatus::default();
    parse_branch("feature", &mut st);
    assert_eq!(st.branch, "feature");
    assert_eq!(st.upstream, None);
    parse_branch("No commits yet on main", &mut st);
    assert_eq!(st.branch, "main");
    parse_branch("HEAD (no branch)", &mut st);
    assert_eq!(st.branch, "detached");
}

// ---- staging and committing ------------------------------------------------------------

#[test]
fn stage_commit_and_diff_in_a_real_repository() {
    let Some(d) = repo("flow") else { return };
    std::fs::write(d.join("a.txt"), "one\n").unwrap();
    let st = read_status(&d).unwrap();
    assert_eq!(st.changes.len(), 1);
    assert!(st.changes[0].is_unstaged() && !st.changes[0].is_staged());
    assert!(diff(&d, "a.txt", false, true).unwrap().contains("+one"));

    stage(&d, &["a.txt".into()]).unwrap();
    let st = read_status(&d).unwrap();
    assert!(st.changes[0].is_staged());
    assert!(diff(&d, "a.txt", true, false).unwrap().contains("+one"));

    unstage(&d, &["a.txt".into()]).unwrap();
    assert!(!read_status(&d).unwrap().changes[0].is_staged());

    stage(&d, &["a.txt".into()]).unwrap();
    commit(&d, "first").unwrap();
    assert_eq!(read_status(&d).unwrap().change_count(), 0);

    std::fs::write(d.join("a.txt"), "two\n").unwrap();
    let st = read_status(&d).unwrap();
    assert_eq!(st.files.get(&d.join("a.txt")), Some(&FileState::Modified));
    assert!(diff(&d, "a.txt", false, false).unwrap().contains("+two"));
    // A name that looks like an option is still just a path.
    std::fs::write(d.join("-n"), "x").unwrap();
    stage(&d, &["-n".into()]).unwrap();
    assert!(read_status(&d)
        .unwrap()
        .changes
        .iter()
        .any(|c| c.rel == "-n" && c.is_staged()));
    assert!(commit(&d, "").is_err());
    cleanup(&[&d]);
}

#[test]
fn status_is_limited_to_the_open_folder() {
    let Some(d) = repo("scope") else { return };
    std::fs::create_dir_all(d.join("sub")).unwrap();
    std::fs::write(d.join("outside.txt"), "x").unwrap();
    std::fs::write(d.join("sub/inside.txt"), "y").unwrap();
    let st = read_status(&d.join("sub")).unwrap();
    assert_eq!(
        st.root, d,
        "paths still resolve against the repository root"
    );
    assert_eq!(st.changes.len(), 1);
    // An all-new folder is reported as the folder itself.
    assert_eq!(st.changes[0].rel, "sub/");
    assert!(!st.files.keys().any(|p| p.ends_with("outside.txt")));
    cleanup(&[&d]);
}

// ---- commit messages ---------------------------------------------------------------------

#[test]
fn prompt_uses_the_staged_diff_only() {
    let Some(d) = repo("prompt") else { return };
    assert!(commit_message_prompt(&d).is_err());
    std::fs::write(d.join("a.txt"), "staged line\n").unwrap();
    std::fs::write(d.join("b.txt"), "not staged\n").unwrap();
    stage(&d, &["a.txt".into()]).unwrap();
    let p = commit_message_prompt(&d).unwrap();
    assert!(p.contains("staged line") && !p.contains("not staged"));
    assert!(p.contains("a.txt"));
    cleanup(&[&d]);
}

#[test]
fn cleans_model_wrapping() {
    assert_eq!(
        clean_message("  Fix bug\n\nBecause.  "),
        "Fix bug\n\nBecause."
    );
    assert_eq!(clean_message("```\nFix bug\n```"), "Fix bug");
    assert_eq!(
        clean_message("```text\nFix bug\n\nbody\n```\n"),
        "Fix bug\n\nbody"
    );
    assert_eq!(clean_message("\"Fix bug\""), "Fix bug");
}

// ---- gutter marks -----------------------------------------------------------------------

#[test]
fn hunks_become_marks() {
    let diff = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2 +2 @@\n-x\n+y\n@@ -5,0 +6,2 @@\n+a\n+b\n@@ -9,2 +11,3 @@\n-p\n-q\n+r\n+s\n+t\n@@ -20,3 +22,0 @@\n-gone\n";
    let m = |row, kind| LineMark { row, kind };
    assert_eq!(
        parse_hunks(diff),
        vec![
            m(1, MarkKind::Modified),
            m(5, MarkKind::Added),
            m(6, MarkKind::Added),
            m(10, MarkKind::Modified),
            m(11, MarkKind::Modified),
            m(12, MarkKind::Added),
            m(22, MarkKind::Deleted),
        ]
    );
    assert!(parse_hunks("not a diff").is_empty());
}

#[test]
fn marks_from_a_real_repository() {
    let Some(d) = repo("marks") else { return };
    commit_file(&d, "f.txt", "1\n2\n3\n4\n", "init");
    std::fs::write(d.join("f.txt"), "1\nTWO\n3\n4\n5\n").unwrap();
    let marks = file_marks(&d, &d.join("f.txt"));
    assert!(marks.contains(&LineMark {
        row: 1,
        kind: MarkKind::Modified
    }));
    assert!(marks.contains(&LineMark {
        row: 4,
        kind: MarkKind::Added
    }));
    assert_eq!(marks.len(), 2);
    assert!(file_marks(&d, &d.join("missing.txt")).is_empty());
    cleanup(&[&d]);
}

// ---- push and pull -----------------------------------------------------------------------

#[test]
fn first_push_of_a_new_branch_sets_the_upstream() {
    let Some((d, bare)) = with_remote("push") else {
        return;
    };
    // A branch that was never pushed: plain `git push` would fail, ours must not.
    assert!(!has_upstream(&d));
    push(&d).unwrap();
    assert!(has_upstream(&d), "upstream is set up by the first push");
    let first = current_branch(&d).unwrap();

    run(&d, &["switch", "-c", "test/new-branch"]).unwrap();
    commit_file(&d, "a.txt", "two\n", "on the new branch");
    assert!(!has_upstream(&d));
    push(&d).unwrap();
    assert!(has_upstream(&d));
    let remote_branches = run(&bare, &["branch", "--list"]).unwrap();
    assert!(remote_branches.contains("test/new-branch") && remote_branches.contains(&first));

    // Later pushes are plain pushes, and pull works now that there is an upstream.
    commit_file(&d, "a.txt", "three\n", "again");
    push(&d).unwrap();
    assert!(pull(&d).is_ok());
    cleanup(&[&d, &bare]);
}

#[test]
fn push_and_pull_explain_what_is_wrong() {
    let Some(d) = repo("pushmsg") else { return };
    // No commits yet: say so instead of git's "src refspec HEAD does not match any".
    assert!(push(&d).unwrap_err().contains("first commit"));
    commit_file(&d, "a.txt", "x\n", "init");
    // A commit, but nowhere to push: the app is told to ask for a remote.
    assert!(push(&d).unwrap_err().contains("no remote"));
    let f = push_checked(&d).unwrap_err();
    assert!(f.no_remote && f.login_command.is_none());
    assert!(pull(&d).unwrap_err().contains("not been pushed"));
    run(&d, &["checkout", "--detach"]).unwrap();
    assert!(push(&d).unwrap_err().contains("detached"));
    assert!(pull(&d).unwrap_err().contains("detached"));
    cleanup(&[&d]);
}

#[test]
fn no_commits_yet_is_not_a_missing_remote() {
    let Some(d) = repo("nocommit") else { return };
    run(
        &d,
        &["remote", "add", "origin", "https://example.com/a/b.git"],
    )
    .unwrap();
    assert!(!has_commits(&d));
    let f = push_checked(&d).unwrap_err();
    assert!(
        !f.no_remote,
        "the remote exists; the problem is the missing commit"
    );
    assert!(f.message.contains("first commit"));
    cleanup(&[&d]);
}

#[test]
fn pull_fast_forwards_new_commits_from_the_remote() {
    let Some((d, bare)) = with_remote("pull") else {
        return;
    };
    push(&d).unwrap();
    // Another clone adds a commit to the remote.
    let other = std::env::temp_dir().join(format!("sennit-git-pull-other-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&other);
    run(
        &d,
        &[
            "clone",
            "-q",
            &bare.to_string_lossy(),
            &other.to_string_lossy(),
        ],
    )
    .unwrap();
    run(&other, &["config", "user.email", "o@example.com"]).unwrap();
    run(&other, &["config", "user.name", "o"]).unwrap();
    commit_file(&other, "b.txt", "from elsewhere\n", "remote commit");
    push(&other).unwrap();
    run(&d, &["fetch", "-q"]).unwrap();
    assert_eq!(read_status(&d).unwrap().behind, 1);
    pull(&d).unwrap();
    assert!(d.join("b.txt").exists());
    assert_eq!(read_status(&d).unwrap().behind, 0);
    cleanup(&[&d, &bare, &other]);
}

#[test]
fn a_repository_with_a_readme_on_the_remote_can_be_joined_and_pushed() {
    // The usual first push to a new GitHub repository: it was created with a README, so
    // the remote already has a history that this project does not share.
    let Some((d, bare)) = with_remote("readme") else {
        return;
    };
    let other =
        std::env::temp_dir().join(format!("sennit-git-readme-other-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&other);
    Command::new("git")
        .args(["clone", "-q"])
        .arg(&bare)
        .arg(&other)
        .output()
        .unwrap();
    run(&other, &["config", "user.email", "o@example.com"]).unwrap();
    run(&other, &["config", "user.name", "o"]).unwrap();
    let branch = current_branch(&d).unwrap();
    run(&other, &["checkout", "-q", "-B", &branch]).unwrap();
    commit_file(&other, "README.md", "readme\n", "Initial commit");
    run(&other, &["push", "-q", "origin", &branch]).unwrap();

    // Our first push is rejected, and the message says what to do.
    let err = push_checked(&d).unwrap_err();
    assert!(err.login_command.is_none());
    assert!(err.message.contains("Fetch, then merge"), "{}", err.message);

    // Fetch, merge the remote branch (unrelated histories are joined), then push.
    run(&d, &["fetch", "-q", "origin"]).unwrap();
    let out = merge_branch(&d, &format!("origin/{branch}")).unwrap();
    assert!(!out.contains("conflicts"), "{out}");
    assert!(d.join("README.md").exists() && d.join("a.txt").exists());
    push(&d).unwrap();
    assert!(has_upstream(&d));
    cleanup(&[&d, &bare, &other]);
}

#[test]
fn explains_a_rejected_push() {
    let rejected =
        "To x\n ! [rejected]        HEAD -> main (fetch first)\nerror: failed to push some refs"
            .to_string();
    let msg = explain_push_error(rejected);
    assert!(msg.contains("[rejected]") && msg.contains("merge the remote branch"));
    assert_eq!(
        explain_push_error("something else".into()),
        "something else"
    );
}

#[test]
fn a_remote_can_be_checked_without_changing_anything() {
    let Some((d, bare)) = with_remote("check") else {
        return;
    };
    // The bare repository is empty until the first push.
    assert_eq!(check_remote(&d, "origin"), RemoteCheck::Reachable(0));
    push(&d).unwrap();
    assert_eq!(check_remote(&d, "origin"), RemoteCheck::Reachable(1));
    // A mistyped address is reported, not hidden until the first push.
    run(
        &d,
        &[
            "remote",
            "add",
            "typo",
            &format!("{}-missing", bare.display()),
        ],
    )
    .unwrap();
    assert!(matches!(
        check_remote(&d, "typo"),
        RemoteCheck::Unreachable(_)
    ));
    assert!(matches!(
        check_remote(&d, "-x"),
        RemoteCheck::Unreachable(_)
    ));
    cleanup(&[&d, &bare]);
}

/// Manual check against a real remote: `SENNIT_LIVE_PUSH_DIR=<clone> cargo test -p ui
/// live_push -- --ignored --nocapture`. Pushes the clone's current branch with the app's
/// own `push_checked`; passes if it works or if it asks for a terminal login.
#[test]
#[ignore = "pushes to a real remote"]
fn live_push() {
    let dir = PathBuf::from(std::env::var("SENNIT_LIVE_PUSH_DIR").expect("set the clone folder"));
    let out = push_checked(&dir);
    eprintln!("push result: {out:?}");
    match out {
        Ok(_) => assert!(has_upstream(&dir)),
        Err(f) => assert!(
            f.login_command.is_some(),
            "not a login problem: {}",
            f.message
        ),
    }
}

#[test]
fn recognises_errors_that_need_a_login() {
    for e in [
        "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
        "remote: Invalid username or password.\nfatal: Authentication failed for 'https://github.com/x/y.git/'",
        "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.",
        "Host key verification failed.\nfatal: Could not read from remote repository.",
    ] {
        assert!(needs_login(e), "{e}");
    }
    for e in [
        "! [rejected] main -> main (non-fast-forward)",
        "fatal: The current branch x has no upstream branch.",
        "error: failed to push some refs",
    ] {
        assert!(!needs_login(e), "{e}");
    }
}

#[test]
fn a_failed_login_says_how_to_retry_in_a_terminal() {
    let hint = with_login_hint(
        "fatal: could not read Username for 'https://x': terminal prompts disabled".into(),
        vec![
            "push".into(),
            "--set-upstream".into(),
            "origin".into(),
            "HEAD".into(),
        ],
    );
    assert_eq!(
        hint.login_command.unwrap(),
        ["git", "push", "--set-upstream", "origin", "HEAD"]
    );
    assert!(with_login_hint("rejected".into(), vec!["push".into()])
        .login_command
        .is_none());
}

// ---- remotes ----------------------------------------------------------------------------

#[test]
fn remotes_can_be_added_changed_and_removed() {
    let Some(d) = repo("remotes") else { return };
    assert!(remotes(&d).is_empty());
    add_remote(&d, "origin", "https://example.com/a/b.git").unwrap();
    add_remote(&d, "backup", "git@example.com:a/b.git").unwrap();
    let list = remotes(&d);
    assert_eq!(list.len(), 2);
    assert!(list
        .iter()
        .any(|r| r.name == "origin" && r.url == "https://example.com/a/b.git"));
    set_remote_url(&d, "origin", "https://example.com/new.git").unwrap();
    assert!(remotes(&d)
        .iter()
        .any(|r| r.name == "origin" && r.url.ends_with("new.git")));
    remove_remote(&d, "backup").unwrap();
    assert_eq!(remotes(&d).len(), 1);
    // Bad input never reaches git as an option.
    assert!(add_remote(&d, "-x", "https://e.com/a.git").is_err());
    assert!(add_remote(&d, "ok", "--upload-pack=evil").is_err());
    assert!(add_remote(&d, "has space", "https://e.com/a.git").is_err());
    assert!(add_remote(&d, "ok", "has space").is_err());
    assert!(add_remote(&d, "ok", "").is_err());
    assert!(
        add_remote(&d, "origin", "https://e.com/other.git").is_err(),
        "no duplicate names"
    );
    cleanup(&[&d]);
}

// ---- branches ---------------------------------------------------------------------------

#[test]
fn branches_can_be_created_switched_and_safely_deleted() {
    let Some(d) = repo("branches") else { return };
    commit_file(&d, "a.txt", "1\n", "init");
    let main = current_branch(&d).unwrap();
    create_branch(&d, "feature/x").unwrap();
    assert_eq!(current_branch(&d).unwrap(), "feature/x");
    commit_file(&d, "b.txt", "2\n", "work on feature");
    let list = branches(&d);
    assert!(list
        .iter()
        .any(|b| b.name == "feature/x" && b.current && !b.remote));
    assert!(list.iter().any(|b| b.name == main && !b.current));
    assert!(create_branch(&d, "bad name").is_err());
    assert!(create_branch(&d, "-x").is_err());
    assert!(create_branch(&d, "a..b").is_err());

    switch_branch(&d, &main).unwrap();
    assert!(!d.join("b.txt").exists());
    // An unmerged branch is refused: no commit can be lost this way.
    assert!(delete_branch(&d, "feature/x").is_err());
    run(&d, &["merge", "-q", "feature/x"]).unwrap();
    delete_branch(&d, "feature/x").unwrap();
    assert!(!branches(&d).iter().any(|b| b.name == "feature/x"));
    cleanup(&[&d]);
}

#[test]
fn switching_to_a_remote_branch_creates_a_tracking_branch() {
    let Some((d, bare)) = with_remote("track") else {
        return;
    };
    push(&d).unwrap();
    create_branch(&d, "shared").unwrap();
    commit_file(&d, "s.txt", "s\n", "shared work");
    push(&d).unwrap();
    let main = branches(&d)
        .into_iter()
        .find(|b| !b.remote && b.name != "shared")
        .unwrap()
        .name;
    switch_branch(&d, &main).unwrap();
    run(&d, &["branch", "-D", "shared"]).unwrap();
    run(&d, &["fetch", "-q"]).unwrap();
    assert!(branches(&d)
        .iter()
        .any(|b| b.remote && b.name == "origin/shared"));
    switch_branch(&d, "origin/shared").unwrap();
    assert_eq!(current_branch(&d).unwrap(), "shared");
    assert!(has_upstream(&d));
    assert!(d.join("s.txt").exists());
    cleanup(&[&d, &bare]);
}

// ---- stash, discard, amend, history --------------------------------------------------

#[test]
fn discarded_changes_can_be_brought_back_from_the_stash() {
    let Some(d) = repo("discard") else { return };
    commit_file(&d, "a.txt", "original\n", "init");
    commit_file(&d, "b.txt", "keep\n", "second");
    std::fs::write(d.join("a.txt"), "my precious edit\n").unwrap();
    std::fs::write(d.join("b.txt"), "other edit\n").unwrap();
    discard_tracked(&d, &["a.txt".into()]).unwrap();
    assert_eq!(
        std::fs::read_to_string(d.join("a.txt")).unwrap(),
        "original\n"
    );
    assert_eq!(
        std::fs::read_to_string(d.join("b.txt")).unwrap(),
        "other edit\n",
        "only the chosen file is discarded"
    );
    let list = stashes(&d);
    assert_eq!(list.len(), 1);
    assert!(list[0].message.contains("Discarded"));
    // Undo: apply the stash, and the edit is back.
    stash_apply(&d, &list[0].id).unwrap();
    assert_eq!(
        std::fs::read_to_string(d.join("a.txt")).unwrap(),
        "my precious edit\n"
    );
    stash_drop(&d, "stash@{0}").unwrap();
    assert!(stashes(&d).is_empty());
    assert!(stash_apply(&d, "--all").is_err());
    assert!(stash_drop(&d, "stash@{x}").is_err());
    cleanup(&[&d]);
}

#[test]
fn stash_save_takes_untracked_files_too() {
    let Some(d) = repo("stashsave") else { return };
    commit_file(&d, "a.txt", "1\n", "init");
    std::fs::write(d.join("a.txt"), "2\n").unwrap();
    std::fs::write(d.join("new.txt"), "n\n").unwrap();
    stash_save(&d, "work in progress").unwrap();
    assert!(!d.join("new.txt").exists());
    assert_eq!(read_status(&d).unwrap().change_count(), 0);
    assert!(stashes(&d)[0].message.contains("work in progress"));
    stash_apply(&d, "stash@{0}").unwrap();
    assert!(d.join("new.txt").exists());
    cleanup(&[&d]);
}

#[test]
fn amend_log_and_show() {
    let Some(d) = repo("amend") else { return };
    commit_file(&d, "a.txt", "1\n", "first");
    commit_file(&d, "a.txt", "2\n", "secnd");
    assert_eq!(last_commit_message(&d).as_deref(), Some("secnd"));
    amend(&d, Some("second")).unwrap();
    assert_eq!(last_commit_message(&d).as_deref(), Some("second"));
    // Amending with staged changes folds them in without making a new commit.
    std::fs::write(d.join("a.txt"), "3\n").unwrap();
    stage(&d, &["a.txt".into()]).unwrap();
    amend(&d, None).unwrap();
    let history = log(&d, 10);
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].subject, "second");
    assert_eq!(history[1].subject, "first");
    let shown = show_commit(&d, &history[0].hash).unwrap();
    assert!(shown.contains("+3"));
    assert!(show_commit(&d, "--all").is_err());
    assert!(show_commit(&d, "").is_err());
    cleanup(&[&d]);
}

#[test]
fn fetch_updates_behind_counts() {
    let Some((d, bare)) = with_remote("fetch") else {
        return;
    };
    push(&d).unwrap();
    let other = std::env::temp_dir().join(format!("sennit-git-fetch-other-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&other);
    run(
        &d,
        &[
            "clone",
            "-q",
            &bare.to_string_lossy(),
            &other.to_string_lossy(),
        ],
    )
    .unwrap();
    run(&other, &["config", "user.email", "o@example.com"]).unwrap();
    run(&other, &["config", "user.name", "o"]).unwrap();
    commit_file(&other, "x.txt", "x\n", "elsewhere");
    push(&other).unwrap();
    assert_eq!(read_status(&d).unwrap().behind, 0);
    fetch_checked(&d).unwrap();
    assert_eq!(read_status(&d).unwrap().behind, 1);
    cleanup(&[&d, &bare, &other]);
}

// ---- merge -------------------------------------------------------------------------------

#[test]
fn a_merge_conflict_can_be_resolved_either_way() {
    let Some(d) = repo("conflict") else { return };
    commit_file(&d, "a.txt", "base\n", "init");
    let main = current_branch(&d).unwrap();
    create_branch(&d, "other").unwrap();
    commit_file(&d, "a.txt", "theirs\n", "their change");
    switch_branch(&d, &main).unwrap();
    commit_file(&d, "a.txt", "ours\n", "our change");
    assert!(
        run(&d, &["merge", "other"]).is_err(),
        "the merge must conflict"
    );
    let st = read_status(&d).unwrap();
    assert_eq!(st.files[&d.join("a.txt")], FileState::Conflicted);
    assert!(st.changes[0].is_conflict());
    resolve_conflict(&d, "a.txt", false).unwrap();
    assert_eq!(
        std::fs::read_to_string(d.join("a.txt")).unwrap(),
        "theirs\n"
    );
    assert!(!read_status(&d).unwrap().changes[0].is_conflict());
    cleanup(&[&d]);
}

#[test]
fn merge_fast_forwards_makes_commits_and_stops_on_conflicts() {
    let Some(d) = repo("merge") else { return };
    commit_file(&d, "a.txt", "base\n", "init");
    let main = current_branch(&d).unwrap();

    // Fast-forward: the branch is simply ahead.
    create_branch(&d, "ff").unwrap();
    commit_file(&d, "ff.txt", "x\n", "on ff");
    switch_branch(&d, &main).unwrap();
    let msg = merge_branch(&d, "ff").unwrap();
    assert!(
        msg.to_lowercase().contains("fast-forward") || msg.contains("Updating"),
        "{msg}"
    );
    assert!(d.join("ff.txt").exists());
    assert!(!merge_in_progress(&d));

    // Diverged, no conflict: a merge commit.
    create_branch(&d, "side").unwrap();
    commit_file(&d, "side.txt", "s\n", "on side");
    switch_branch(&d, &main).unwrap();
    commit_file(&d, "main.txt", "m\n", "on main");
    merge_branch(&d, "side").unwrap();
    assert!(d.join("side.txt").exists() && d.join("main.txt").exists());
    assert!(log(&d, 1)[0].subject.starts_with("Merge"));

    // Conflict: it stops, the merge stays open, and abort restores everything.
    create_branch(&d, "clash").unwrap();
    commit_file(&d, "a.txt", "theirs\n", "their edit");
    switch_branch(&d, &main).unwrap();
    commit_file(&d, "a.txt", "ours\n", "our edit");
    let out = merge_branch(&d, "clash").unwrap();
    assert!(out.contains("conflicts"), "{out}");
    assert!(merge_in_progress(&d));
    assert!(read_status(&d).unwrap().merging);
    assert!(merge_message(&d).unwrap().to_lowercase().contains("merge"));
    assert!(
        merge_branch(&d, "side").is_err(),
        "no second merge during one"
    );
    merge_abort(&d).unwrap();
    assert!(!merge_in_progress(&d));
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "ours\n");

    // Resolve and finish a conflicted merge by committing.
    merge_branch(&d, "clash").unwrap();
    resolve_conflict(&d, "a.txt", false).unwrap();
    commit(&d, "Merge clash").unwrap();
    assert!(!merge_in_progress(&d));
    assert_eq!(
        std::fs::read_to_string(d.join("a.txt")).unwrap(),
        "theirs\n"
    );

    assert!(merge_branch(&d, "-x").is_err());
    assert!(merge_branch(&d, "no-such-branch").is_err());
    cleanup(&[&d]);
}

// ---- clone, init ------------------------------------------------------------------------

#[test]
fn repo_names_come_from_the_address() {
    for (url, want) in [
        ("https://github.com/NotExenis/Sennit.git", Some("Sennit")),
        ("https://github.com/NotExenis/Sennit", Some("Sennit")),
        ("https://github.com/a/b.git/", Some("b")),
        ("git@github.com:a/b.git", Some("b")),
        ("ssh://git@host:22/srv/repo.git", Some("repo")),
        ("/srv/git/project.git", Some("project")),
        ("C:\\repos\\thing.git", Some("thing")),
        ("https://example.com/", Some("example.com")),
        ("https://example.com/..", None),
        ("", None),
    ] {
        assert_eq!(repo_name_from_url(url).as_deref(), want, "{url}");
    }
}

#[test]
fn clone_copies_a_repository_and_refuses_unsafe_targets() {
    let Some((work, bare)) = with_remote("clone") else {
        return;
    };
    push(&work).unwrap();
    let parent =
        std::env::temp_dir().join(format!("sennit-git-clone-parent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    std::fs::create_dir_all(&parent).unwrap();
    let dest = parent.join("copy");
    clone_checked(&bare.to_string_lossy(), &dest).unwrap();
    assert!(dest.join("a.txt").exists());
    assert!(read_status(&dest).is_some());
    // The folder is taken now, and an empty existing folder is fine.
    assert!(clone_checked(&bare.to_string_lossy(), &dest).is_err());
    let empty = parent.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    clone_checked(&bare.to_string_lossy(), &empty).unwrap();
    // Bad addresses never become options.
    assert!(clone_args("--upload-pack=evil", &parent.join("x")).is_err());
    assert!(clone_args("", &parent.join("x")).is_err());
    let args = clone_args("https://e.com/a.git", &parent.join("x")).unwrap();
    assert_eq!(&args[..2], ["clone", "--"]);
    cleanup(&[&work, &bare, &parent]);
}

#[test]
fn init_makes_a_repository() {
    let d = std::env::temp_dir().join(format!("sennit-git-init-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    if Command::new("git").arg("--version").output().is_err() {
        return;
    }
    assert!(read_status(&d).is_none());
    init(&d).unwrap();
    assert!(read_status(&d).is_some());
    cleanup(&[&d]);
}

// ---- single hunks -------------------------------------------------------------------------

#[test]
fn a_single_hunk_can_be_staged_and_unstaged() {
    let Some(d) = repo("hunks") else { return };
    let original: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    commit_file(&d, "f.txt", &original, "init");
    let edited = original
        .replace("line 2\n", "line TWO\n")
        .replace("line 28\n", "line 28 changed\n");
    std::fs::write(d.join("f.txt"), &edited).unwrap();
    let diff = run(&d, &["diff", "--no-color", "-U1", "--", "f.txt"]).unwrap();
    let (header, hunks) = split_diff(&diff);
    assert_eq!(hunks.len(), 2, "two separate hunks: {diff}");

    // Stage only the second hunk.
    apply_to_index(&d, &hunk_patch(&header, &hunks[1]), false).unwrap();
    let staged = run(&d, &["diff", "--cached", "--no-color", "--", "f.txt"]).unwrap();
    assert!(staged.contains("line 28 changed") && !staged.contains("line TWO"));
    // The file on disk still has both edits.
    assert_eq!(std::fs::read_to_string(d.join("f.txt")).unwrap(), edited);

    // And take it out of the index again.
    apply_to_index(&d, &hunk_patch(&header, &hunks[1]), true).unwrap();
    assert!(run(&d, &["diff", "--cached", "--", "f.txt"])
        .unwrap()
        .is_empty());
    assert!(apply_to_index(&d, "not a patch", false).is_err());
    cleanup(&[&d]);
}

#[test]
fn staged_hunks_keep_trailing_spaces_and_crlf_exactly() {
    let Some(d) = repo("hunk-exact") else { return };
    let original = "a\r\nb\r\nlast  \r\n";
    commit_file(&d, "f.txt", original, "init");
    // The last line keeps its trailing spaces; the CRLF stays.
    let edited = "a\r\nb\r\nlast changed  \r\n";
    std::fs::write(d.join("f.txt"), edited).unwrap();
    let (_, (header, hunks)) = diff_with_hunks(&d, "f.txt", false, false).unwrap();
    assert_eq!(hunks.len(), 1);
    apply_to_index(&d, &hunk_patch(&header, &hunks[0]), false).unwrap();
    let staged = run_raw(&d, &["show", ":f.txt"]).unwrap();
    assert_eq!(staged, edited, "the index gets exactly what is on disk");
    cleanup(&[&d]);
}

#[test]
fn diffs_too_long_to_show_offer_no_hunks() {
    let Some(d) = repo("hunk-long") else { return };
    let original: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
    commit_file(&d, "big.txt", &original, "init");
    std::fs::write(d.join("big.txt"), original.replace("line ", "LINE ")).unwrap();
    let (shown, (_, hunks)) = diff_with_hunks(&d, "big.txt", false, false).unwrap();
    assert!(shown.ends_with("(diff cut off)"));
    assert!(hunks.is_empty());
    cleanup(&[&d]);
}

#[core::prelude::v1::test]
fn viewer_patch_turns_new_files_and_commits_into_patches() {
    let new = viewer_patch("New file src/a.rs\n+one\n+two\n", "src/a.rs");
    assert!(new.starts_with("diff --git a/src/a.rs b/src/a.rs\nnew file mode"));
    assert!(new.contains("@@ -0,0 +1,2 @@\n+one\n+two\n"));
    let commit = "commit abc\nAuthor: t\n\n    msg\n\ndiff --git a/x b/x\n--- a/x\n";
    assert!(viewer_patch(commit, "").starts_with("diff --git a/x b/x"));
    let plain = "diff --git a/x b/x\n--- a/x\n";
    assert_eq!(viewer_patch(plain, "x"), plain);
    assert_eq!(viewer_patch("", "x"), "");
}

#[core::prelude::v1::test]
fn suggested_messages_are_short_and_name_the_files() {
    let c = |rel: &str, index, worktree| Change {
        rel: rel.into(),
        index,
        worktree,
    };
    assert_eq!(
        suggest_message(&[c("src/scm.rs", 'M', ' ')]),
        "Update scm.rs"
    );
    assert_eq!(
        suggest_message(&[c("a.md", '?', '?'), c("docs/", '?', '?')]),
        "Add a.md and docs"
    );
    assert_eq!(suggest_message(&[c("old.txt", 'D', ' ')]), "Remove old.txt");
    let many: Vec<Change> = ["a", "b", "c", "d", "e"]
        .iter()
        .map(|n| c(n, 'M', ' '))
        .collect();
    assert_eq!(suggest_message(&many), "Update a, b and 3 other files");
}
