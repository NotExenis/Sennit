//! Several accounts trying the same task at once, each in its own copy of the project: a git
//! worktree in the app's data folder, started from the folder exactly as it is (unsaved to git
//! or not). What a copy changed is read against that start, checked with the project's test
//! command, and the one the user keeps is applied to their folder as a patch.
//!
//! UI-free, and everything here blocks: call it off the UI thread.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Commits made here are the app's, not the user's: git needs a name for them.
const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "Sennit"),
    ("GIT_AUTHOR_EMAIL", "sennit@localhost"),
    ("GIT_COMMITTER_NAME", "Sennit"),
    ("GIT_COMMITTER_EMAIL", "sennit@localhost"),
];

/// How much of a check's output is kept (its end, where the summary is).
const OUTPUT_MAX: usize = 6000;

/// How long a check may run before it is stopped.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// A git invocation: where, with which index, and what goes to its input.
struct Git<'a> {
    dir: &'a Path,
    index: Option<&'a Path>,
    input: Option<&'a [u8]>,
}

impl<'a> Git<'a> {
    fn at(dir: &'a Path) -> Self {
        Self {
            dir,
            index: None,
            input: None,
        }
    }

    fn index(mut self, index: &'a Path) -> Self {
        self.index = Some(index);
        self
    }

    fn input(mut self, input: &'a [u8]) -> Self {
        self.input = Some(input);
        self
    }

    /// Output on success, git's error text on failure.
    fn run(&self, args: &[&str]) -> Result<String, String> {
        let mut cmd = Command::new("git");
        agents::quiet_std(&mut cmd)
            .arg("-C")
            .arg(self.dir)
            // Files go in and out byte for byte. Git for Windows turns this on, which would
            // rewrite the line endings in the copies and in the files a kept attempt touches.
            .args(["-c", "core.autocrlf=false"])
            .args(args)
            .envs(IDENTITY)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(if self.input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(i) = self.index {
            cmd.env("GIT_INDEX_FILE", i);
        }
        let mut child = cmd.spawn().map_err(|e| format!("could not run git: {e}"))?;
        if let (Some(data), Some(mut stdin)) = (self.input, child.stdin.take()) {
            // A failed write shows up as git's own error below.
            let _ = stdin.write_all(data);
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("git failed: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if err.is_empty() {
                format!("git {} failed", args.first().unwrap_or(&""))
            } else {
                err
            })
        }
    }
}

/// A temporary index file, removed when dropped. Using one leaves the user's own staging
/// area (and the agent's) alone.
struct TempIndex(PathBuf);

impl TempIndex {
    fn new(scratch: &Path) -> Result<Self, String> {
        static N: AtomicU64 = AtomicU64::new(0);
        std::fs::create_dir_all(scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
        let n = N.fetch_add(1, Ordering::Relaxed);
        Ok(Self(
            scratch.join(format!("index-{}-{n}", std::process::id())),
        ))
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Where a folder sits in its repository.
#[derive(Debug, Clone, PartialEq)]
pub struct Repo {
    pub root: PathBuf,
    /// The folder relative to `root` (empty at the top).
    pub prefix: PathBuf,
}

/// The repository the folder belongs to.
pub fn repo_of(folder: &Path) -> Result<Repo, String> {
    let top = Git::at(folder)
        .run(&["rev-parse", "--show-toplevel"])
        .map_err(|_| "This folder is not in a git repository.".to_string())?;
    let root = PathBuf::from(top.trim());
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let prefix = canon(folder)
        .strip_prefix(canon(&root))
        .map(Path::to_path_buf)
        .unwrap_or_default();
    Ok(Repo { root, prefix })
}

/// A commit of the repository's files as they are now, saved to git or not (ignored files
/// left out). Nothing the user sees changes: no branch moves, the staging area stays.
pub fn snapshot(root: &Path, scratch: &Path) -> Result<String, String> {
    let index = TempIndex::new(scratch)?;
    let git = || Git::at(root).index(&index.0);
    let head = Git::at(root)
        .run(&["rev-parse", "-q", "--verify", "HEAD^{commit}"])
        .ok()
        .map(|h| h.trim().to_string());
    if let Some(h) = &head {
        git().run(&["read-tree", h])?;
    }
    git().run(&["add", "-A", "--", "."])?;
    let tree = git().run(&["write-tree"])?;
    let mut args = vec![
        "commit-tree",
        "--no-gpg-sign",
        tree.trim(),
        "-m",
        "Sennit: start of attempts",
    ];
    if let Some(h) = &head {
        args.extend(["-p", h.as_str()]);
    }
    Ok(git().run(&args)?.trim().to_string())
}

fn pin_ref(group: i64) -> String {
    format!("refs/sennit/attempts/{group}")
}

/// Keeps the start commit from being cleaned away by git while the attempts exist.
pub fn pin(root: &Path, group: i64, commit: &str) -> Result<(), String> {
    Git::at(root)
        .run(&["update-ref", &pin_ref(group), commit])
        .map(drop)
}

pub fn unpin(root: &Path, group: i64) {
    let _ = Git::at(root).run(&["update-ref", "-d", &pin_ref(group)]);
}

/// The app's own folder for a group: its copies, and the diffs written for them.
pub fn group_dir(data: &Path, group: i64) -> PathBuf {
    data.join("attempts").join(group.to_string())
}

/// Where attempt `n` of `group` works.
pub fn copy_dir(data: &Path, group: i64, n: usize) -> PathBuf {
    group_dir(data, group).join(n.to_string())
}

/// Removes every copy of a group, its pin and its folder.
pub fn remove_group(root: &Path, data: &Path, group: i64, copies: &[PathBuf]) {
    for d in copies {
        let _ = remove_copy(root, d);
    }
    unpin(root, group);
    let _ = std::fs::remove_dir_all(group_dir(data, group));
}

/// Makes a copy of the repository at `commit` in `dir` (not on any branch).
pub fn add_copy(root: &Path, dir: &Path, commit: &str) -> Result<(), String> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let d = dir.to_string_lossy();
    Git::at(root)
        .run(&["worktree", "add", "--detach", "--quiet", &d, commit])
        .map(drop)
}

/// Removes a copy and git's record of it.
pub fn remove_copy(root: &Path, dir: &Path) -> Result<(), String> {
    let d = dir.to_string_lossy();
    let removed = Git::at(root).run(&["worktree", "remove", "--force", &d]);
    if removed.is_err() && dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let _ = Git::at(root).run(&["worktree", "prune"]);
    Ok(())
}

/// One file an attempt changed.
#[derive(Debug, Clone, PartialEq)]
pub struct FileStat {
    pub path: String,
    /// Lines added and removed; `None` for binary files.
    pub lines: Option<(u32, u32)>,
}

/// What an attempt changed since the start.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Changes {
    pub files: Vec<FileStat>,
    /// As a patch from the repository's top, binary files included.
    pub patch: String,
}

impl Changes {
    /// Lines added and removed in all text files.
    pub fn totals(&self) -> (u32, u32) {
        self.files
            .iter()
            .filter_map(|f| f.lines)
            .fold((0, 0), |(a, r), (x, y)| (a + x, r + y))
    }
}

fn parse_numstat(out: &str) -> Vec<FileStat> {
    out.lines()
        .filter_map(|l| {
            let mut parts = l.splitn(3, '\t');
            let (added, removed, path) = (parts.next()?, parts.next()?, parts.next()?);
            let lines = added.parse().ok().zip(removed.parse().ok());
            Some(FileStat {
                path: path.to_string(),
                lines,
            })
        })
        .collect()
}

/// Everything changed in copy `dir` since `base`, new files included, whatever the agent did
/// with git in the meantime.
pub fn changes(dir: &Path, base: &str, scratch: &Path) -> Result<Changes, String> {
    let index = TempIndex::new(scratch)?;
    let git = || Git::at(dir).index(&index.0);
    git().run(&["read-tree", base])?;
    git().run(&["add", "-A", "--", "."])?;
    let numstat = git().run(&["diff", "--cached", "--numstat", "--no-renames", base])?;
    let patch = git().run(&["diff", "--cached", "--binary", "--no-renames", base])?;
    Ok(Changes {
        files: parse_numstat(&numstat),
        patch,
    })
}

/// Applies an attempt's patch to the user's folder. Refuses, changing nothing, if their files
/// changed in the same places since the attempts started.
pub fn keep(root: &Path, patch: &str) -> Result<(), String> {
    if patch.trim().is_empty() {
        return Err("This attempt changed nothing.".into());
    }
    let git = || Git::at(root).input(patch.as_bytes());
    git()
        .run(&["apply", "--check", "--binary", "-"])
        .map_err(|e| format!("It no longer fits your files, which changed since: {e}"))?;
    git().run(&["apply", "--binary", "-"]).map(drop)
}

/// The outcome of a check command.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckResult {
    pub ok: bool,
    /// The end of what it printed (both streams).
    pub output: String,
    /// It was stopped before it ended by itself.
    pub cut_short: bool,
}

/// The last `max` bytes of `text`, starting at a line if one starts near there.
fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut at = text.len() - max;
    while !text.is_char_boundary(at) {
        at += 1;
    }
    let cut = &text[at..];
    let cut = cut.split_once('\n').map_or(cut, |(_, rest)| rest);
    format!("…\n{cut}")
}

/// Runs `command` with the system shell in `dir`. `CI` is set, so test tools do not wait in a
/// watch mode. Stopped after `timeout`.
pub fn run_check(dir: &Path, command: &str, timeout: Duration) -> CheckResult {
    run_check_until(dir, command, timeout, &AtomicBool::new(false))
}

/// `run_check` that also ends when `cancel` is set.
pub fn run_check_until(
    dir: &Path,
    command: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> CheckResult {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", command]);
        c
    };
    agents::quiet_std(&mut cmd)
        .current_dir(dir)
        .env("CI", "1")
        // Python's compiled files go by whole seconds and can miss a quick edit.
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Its own process group, so a timeout stops what it started too.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return CheckResult {
                ok: false,
                output: format!("Could not run the check: {e}"),
                cut_short: false,
            }
        }
    };
    let read = |s: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut s) = s {
                let _ = s.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = read(child.stdout.take().map(|s| Box::new(s) as _));
    let err = read(child.stderr.take().map(|s| Box::new(s) as _));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() < timeout && !cancel.load(Ordering::Relaxed) => {
                std::thread::sleep(Duration::from_millis(100))
            }
            _ => {
                stop(&mut child);
                break None;
            }
        }
    };
    let mut text = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
    let errors = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
    if !errors.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&errors);
    }
    let mut output = tail(text.trim_end(), OUTPUT_MAX);
    if status.is_none() {
        output.push_str(&format!(
            "\n\nStopped after {} minutes.",
            timeout.as_secs() / 60
        ));
    }
    CheckResult {
        ok: status.is_some_and(|s| s.success()),
        output,
        cut_short: status.is_none(),
    }
}

fn stop(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let group = format!("-{}", child.id());
        let _ = Command::new("kill")
            .args(["-KILL", "--", &group])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A likely test command for the project in `folder`, or empty.
pub fn guess_check(folder: &Path) -> String {
    let has = |name: &str| folder.join(name).exists();
    let package_test = || {
        let text = std::fs::read_to_string(folder.join("package.json")).ok()?;
        let v: serde_json::Value = serde_json::from_str(&text).ok()?;
        let test = v["scripts"]["test"].as_str()?;
        // npm's placeholder for "no tests".
        (!test.contains("no test specified")).then_some(())
    };
    let make_test = || {
        let text = std::fs::read_to_string(folder.join("Makefile")).ok()?;
        text.lines().any(|l| l.starts_with("test:")).then_some(())
    };
    if has("Cargo.toml") {
        "cargo test"
    } else if has("package.json") && package_test().is_some() {
        if has("pnpm-lock.yaml") {
            "pnpm test"
        } else if has("yarn.lock") {
            "yarn test"
        } else if has("bun.lockb") || has("bun.lock") {
            "bun test"
        } else {
            "npm test"
        }
    } else if has("go.mod") {
        "go test ./..."
    } else if has("pyproject.toml") || has("pytest.ini") || has("setup.py") {
        "pytest"
    } else if make_test().is_some() {
        "make test"
    } else {
        ""
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sennit-test-att-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        Git::at(dir).run(args).unwrap()
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    /// A repository with one commit, plus an unsaved edit, a new file and an ignored one.
    fn project(tag: &str) -> (PathBuf, PathBuf) {
        let d = tempdir(tag);
        let repo = d.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        write(&repo.join("src/a.txt"), "one\ntwo\nthree\n");
        write(&repo.join(".gitignore"), "target/\n");
        git(&repo, &["add", "-A"]);
        git(
            &repo,
            &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "first"],
        );
        write(&repo.join("src/a.txt"), "one\nTWO\nthree\n");
        write(&repo.join("src/new.txt"), "new\n");
        write(&repo.join("target/big.bin"), "build output");
        git(&repo, &["add", "src/new.txt"]);
        (d, repo)
    }

    #[core::prelude::v1::test]
    fn a_copy_starts_from_the_folder_as_it_is_and_its_work_can_be_kept() {
        let (d, repo) = project("flow");
        let scratch = d.join("scratch");
        let status_before = git(&repo, &["status", "--porcelain"]);
        let head_before = git(&repo, &["rev-parse", "HEAD"]);

        let base = snapshot(&repo, &scratch).unwrap();
        pin(&repo, 7, &base).unwrap();
        assert_eq!(git(&repo, &["status", "--porcelain"]), status_before);
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head_before);

        let copy = copy_dir(&d.join("data"), 7, 1);
        add_copy(&repo, &copy, &base).unwrap();
        assert_eq!(read(&copy.join("src/a.txt")), "one\nTWO\nthree\n");
        assert_eq!(read(&copy.join("src/new.txt")), "new\n");
        assert!(!copy.join("target").exists(), "ignored files stay behind");
        assert_eq!(changes(&copy, &base, &scratch).unwrap(), Changes::default());

        // The agent edits, adds a file, and even commits part of it.
        write(&copy.join("src/a.txt"), "one\nTWO\nthree\nfour\n");
        write(&copy.join("src/b.txt"), "bee\n");
        git(&copy, &["add", "src/b.txt"]);
        git(
            &copy,
            &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "agent"],
        );
        std::fs::remove_file(copy.join("src/new.txt")).unwrap();
        let c = changes(&copy, &base, &scratch).unwrap();
        let paths: Vec<_> = c.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["src/a.txt", "src/b.txt", "src/new.txt"]);
        assert_eq!(c.totals(), (2, 1));

        keep(&repo, &c.patch).unwrap();
        assert_eq!(read(&repo.join("src/a.txt")), "one\nTWO\nthree\nfour\n");
        assert_eq!(read(&repo.join("src/b.txt")), "bee\n");
        assert!(!repo.join("src/new.txt").exists());
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head_before);

        remove_copy(&repo, &copy).unwrap();
        unpin(&repo, 7);
        assert!(!copy.exists());
        assert!(!git(&repo, &["worktree", "list"]).contains("attempts"));
        assert!(Git::at(&repo).run(&["rev-parse", &pin_ref(7)]).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Git for Windows' default setting, with files of both kinds in the folder.
    #[core::prelude::v1::test]
    fn line_endings_survive_whatever_git_is_set_to() {
        let (d, repo) = project("crlf");
        let scratch = d.join("scratch");
        git(&repo, &["config", "core.autocrlf", "true"]);
        write(&repo.join("src/win.txt"), "one\r\ntwo\r\n");
        // As an agent runs git: with the user's own settings.
        let own_git = |dir: &Path, args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .envs(IDENTITY)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        };

        let base = snapshot(&repo, &scratch).unwrap();
        let copy = copy_dir(&d.join("data"), 3, 1);
        add_copy(&repo, &copy, &base).unwrap();
        assert_eq!(read(&copy.join("src/a.txt")), "one\nTWO\nthree\n");
        assert_eq!(read(&copy.join("src/win.txt")), "one\r\ntwo\r\n");
        assert_eq!(own_git(&copy, &["status", "--porcelain"]), "");

        write(&copy.join("src/a.txt"), "one\nTWO\nthree\nfour\n");
        write(&copy.join("src/win.txt"), "one\r\nTWO\r\n");
        own_git(&copy, &["add", "-A"]);
        own_git(
            &copy,
            &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "agent"],
        );
        let c = changes(&copy, &base, &scratch).unwrap();
        assert_eq!(c.totals(), (2, 1), "only the edited lines");

        keep(&repo, &c.patch).unwrap();
        assert_eq!(read(&repo.join("src/a.txt")), "one\nTWO\nthree\nfour\n");
        assert_eq!(read(&repo.join("src/win.txt")), "one\r\nTWO\r\n");
        remove_copy(&repo, &copy).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[core::prelude::v1::test]
    fn keeping_refuses_when_the_folder_changed_in_the_same_place() {
        let (d, repo) = project("conflict");
        let scratch = d.join("scratch");
        let base = snapshot(&repo, &scratch).unwrap();
        let copy = copy_dir(&d.join("data"), 1, 1);
        add_copy(&repo, &copy, &base).unwrap();
        write(&copy.join("src/a.txt"), "one\nagent\nthree\n");
        let c = changes(&copy, &base, &scratch).unwrap();
        write(&repo.join("src/a.txt"), "one\nme\nthree\n");
        assert!(keep(&repo, &c.patch).is_err());
        assert_eq!(
            read(&repo.join("src/a.txt")),
            "one\nme\nthree\n",
            "untouched"
        );
        assert!(keep(&repo, "").is_err());
        remove_copy(&repo, &copy).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[core::prelude::v1::test]
    fn finds_the_folder_inside_its_repository() {
        let (d, repo) = project("prefix");
        assert_eq!(repo_of(&repo.join("src")).unwrap().prefix, Path::new("src"));
        assert_eq!(repo_of(&repo).unwrap().prefix, Path::new(""));
        assert!(repo_of(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn checks_report_passing_failing_and_stuck_commands() {
        let d = tempdir("check");
        let pass = run_check(&d, "echo ok; echo warn >&2", CHECK_TIMEOUT);
        assert!(pass.ok);
        assert_eq!(pass.output, "ok\nwarn");
        let fail = run_check(&d, "echo $CI; exit 3", CHECK_TIMEOUT);
        assert!(!fail.ok);
        assert_eq!(fail.output, "1");
        let t = Instant::now();
        let stuck = run_check(&d, "sleep 30 & sleep 30", Duration::from_millis(300));
        assert!(!stuck.ok && stuck.output.contains("Stopped"));
        assert!(t.elapsed() < Duration::from_secs(10));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[core::prelude::v1::test]
    fn guesses_the_test_command() {
        let d = tempdir("guess");
        assert_eq!(guess_check(&d), "");
        write(
            &d.join("package.json"),
            r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#,
        );
        assert_eq!(guess_check(&d), "", "npm's placeholder");
        write(&d.join("package.json"), r#"{"scripts":{"test":"vitest"}}"#);
        write(&d.join("pnpm-lock.yaml"), "");
        assert_eq!(guess_check(&d), "pnpm test");
        write(&d.join("Cargo.toml"), "");
        assert_eq!(guess_check(&d), "cargo test");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[core::prelude::v1::test]
    fn long_output_keeps_its_end() {
        let text: String = (0..2000).map(|i| format!("line {i}\n")).collect();
        let t = tail(&text, 100);
        assert!(t.starts_with("…\nline "));
        assert!(t.ends_with("line 1999\n"));
        assert!(t.len() < 110);
        assert_eq!(tail("short", 100), "short");
    }
}
