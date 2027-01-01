//! Proof view: which parts of an agent's change does the project's check notice? Each part is
//! taken out alone in a hidden copy of the project (see `attempts.rs`) and the check is run
//! without it. The user's own files are never touched.
//!
//! UI-free, and `run` and `clean_up` block: call them off the UI thread.

use crate::attempts::{self, CheckResult};
use crate::disk_changes::without_parts;
use agents::Hunk;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Something the agent changed that can be taken out alone.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub path: PathBuf,
    /// `None`: the whole file, which the agent created and which has no separate pieces.
    pub hunk: Option<Hunk>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mark {
    Waiting,
    Checking,
    /// The check fails without it. Holds what the check printed about that.
    Proven(String),
    /// Without it the project does not build or load, so no test had a say. Holds the same.
    Builds(String),
    /// The check passes without it.
    Loose,
    /// The check passes without it, and also with the whole file broken on purpose.
    Unread,
    /// Not judged, and why.
    Unknown(String),
}

pub struct Job {
    /// The app's data folder.
    pub data: PathBuf,
    /// The folder the check runs in.
    pub folder: PathBuf,
    pub command: String,
    pub parts: Vec<Part>,
}

/// How much of a failing check's output goes with a mark, in lines.
const REASON_LINES: usize = 12;

/// What a file holds when it is broken on purpose: an error in about every language.
const BROKEN: &str = "]}) broken on purpose by Sennit\n";

/// Runs the job, reporting each part's mark as it changes. An error means that no (further)
/// part could be judged. Ends early, without an error, once `stop` is set.
pub fn run(job: &Job, stop: &AtomicBool, report: impl FnMut(usize, Mark)) -> Result<(), String> {
    match judge_all(job, stop, report) {
        Ok(()) | Err(End::Stopped) => Ok(()),
        Err(End::Failed(why)) => Err(why),
    }
}

/// Why judging ended before every part had its turn.
enum End {
    Stopped,
    Failed(String),
}

impl From<String> for End {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

fn judge_all(job: &Job, stop: &AtomicBool, mut report: impl FnMut(usize, Mark)) -> Result<(), End> {
    let repo = attempts::repo_of(&job.folder)?;
    let base = attempts::snapshot(&repo.root, &job.data.join("proof").join("tmp"))?;
    // An attempt's folder may be removed while this runs.
    let copy = Copy::make(&job.data, &attempts::main_root(&repo.root), &base)?;
    let run_in = copy.dir.join(&repo.prefix);

    let mut todo = Vec::new();
    for (i, part) in job.parts.iter().enumerate() {
        match plan(part, &job.folder, &run_in, &copy.dir) {
            Ok(p) => todo.push((i, p)),
            Err(why) => report(i, Mark::Unknown(why)),
        }
    }
    if todo.is_empty() || stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let mut bench = Bench {
        job,
        stop,
        root: repo.root,
        copy,
        run_in,
        base,
        limit: attempts::CHECK_TIMEOUT,
        spoiled: false,
        repeats: false,
    };
    bench.link_packages();

    let started = Instant::now();
    let whole = bench.check()?;
    if !whole.ok {
        return Err(End::Failed(format!(
            "The check already fails with every change in place, so it cannot tell which ones \
             matter. It ran in a fresh copy, without files that git ignores.\n{}",
            last_lines(&whole.output, REASON_LINES)
        )));
    }
    // Taking something out can make a program wait forever.
    bench.limit = (started.elapsed() * 3 + Duration::from_secs(60)).min(attempts::CHECK_TIMEOUT);

    let mut files = Files::default();
    let mut left: HashMap<PathBuf, usize> = HashMap::new();
    for (_, plan) in &todo {
        *left.entry(plan.file.clone()).or_default() += 1;
    }
    // The parts the check did not react to.
    let mut quiet: Vec<(usize, Plan)> = Vec::new();
    for (i, plan) in todo {
        if files.unread.contains(&plan.file) {
            report(i, Mark::Unread);
            continue;
        }
        report(i, Mark::Checking);
        let more = left.get_mut(&plan.file).is_some_and(|n| {
            *n -= 1;
            *n > 0
        });
        if let Some(mark) = bench.judge(&plan)? {
            files.noticed.insert(plan.file);
            report(i, mark);
            continue;
        }
        // A new file can have many parts. When nothing uses it, that shows after a few.
        let alike = quiet.iter().filter(|(_, q)| q.file == plan.file).count();
        if more && alike + 1 == ENOUGH_QUIET {
            files.settle(&mut bench, &plan)?;
        }
        quiet.push((i, plan));
        report(i, Mark::Waiting);
    }

    for (i, plan) in quiet {
        if !files.known(&plan.file) {
            report(i, Mark::Checking);
            files.settle(&mut bench, &plan)?;
        }
        let read = files.noticed.contains(&plan.file);
        report(i, if read { Mark::Loose } else { Mark::Unread });
    }
    Ok(())
}

/// After how many parts of a file that nothing noticed it is worth asking if it is read at all.
const ENOUGH_QUIET: usize = 2;

/// Passing without a part says nothing if the check never reads this copy of the file: linked
/// packages can lead it to the user's own files, and a pipe can hide that it failed.
#[derive(Default)]
struct Files {
    /// The check reacted to a change in these.
    noticed: HashSet<PathBuf>,
    unread: HashSet<PathBuf>,
}

impl Files {
    fn known(&self, file: &Path) -> bool {
        self.noticed.contains(file) || self.unread.contains(file)
    }

    /// Finds out whether the check reads the file of this part.
    fn settle(&mut self, bench: &mut Bench, plan: &Plan) -> Result<(), End> {
        if !self.known(&plan.file) {
            let ok = bench.passes_broken(plan)?;
            let list = if ok {
                &mut self.unread
            } else {
                &mut self.noticed
            };
            list.insert(plan.file.clone());
        }
        Ok(())
    }
}

/// The copy and the check that runs in it. A check that fails can leave things behind (a
/// database, a lock file) that make it fail from then on, whatever is taken out. So a failure
/// counts only if the check passes again with everything back in place, if need be in a new copy.
struct Bench<'a> {
    job: &'a Job,
    stop: &'a AtomicBool,
    /// The top of the user's folder, or of the attempt.
    root: PathBuf,
    copy: Copy,
    run_in: PathBuf,
    base: String,
    limit: Duration,
    /// Something was left behind: the next part needs a new copy.
    spoiled: bool,
    /// The check is known to pass more than once in the same copy.
    repeats: bool,
}

impl Bench<'_> {
    fn check(&self) -> Result<CheckResult, End> {
        let r = attempts::run_check_until(&self.run_in, &self.job.command, self.limit, self.stop);
        if self.stop.load(Ordering::Relaxed) {
            return Err(End::Stopped);
        }
        Ok(r)
    }

    /// The check with everything in place; some tests fail now and then, so it gets two tries.
    fn passes(&self) -> Result<bool, End> {
        Ok(self.check()?.ok || self.check()?.ok)
    }

    fn check_without(&self, plan: &Plan) -> Result<CheckResult, End> {
        plan.take_out()?;
        let r = self.check()?;
        plan.put_back()?;
        Ok(r)
    }

    fn link_packages(&self) {
        if !installs(&self.job.command) {
            link_packages(&self.root, &self.copy.dir);
            link_packages(&self.job.folder, &self.run_in);
        }
    }

    fn renew(&mut self) -> Result<(), End> {
        self.copy.renew(&self.base)?;
        self.link_packages();
        self.spoiled = false;
        Ok(())
    }

    fn renew_if_spoiled(&mut self) -> Result<(), End> {
        if self.spoiled {
            self.renew()?;
        }
        Ok(())
    }

    /// The mark of a part, or `None` if the check passes without it.
    fn judge(&mut self, plan: &Plan) -> Result<Option<Mark>, End> {
        self.renew_if_spoiled()?;
        let first = self.check_without(plan)?;
        if first.ok {
            return Ok(None);
        }
        let clean = self.check()?.ok;
        if first.cut_short {
            self.spoiled = !clean;
            let why = "The check did not finish without it.";
            return Ok(Some(Mark::Unknown(why.into())));
        }
        if !clean {
            self.start_over()?;
        }
        // Some tests fail now and then: only a second failure counts.
        let second = self.check_without(plan)?;
        self.spoiled = !clean && !second.ok;
        Ok(Some(if second.ok {
            Mark::Unknown(format!(
                "The check failed without it once and then passed:\n{}",
                reason(&first.output)
            ))
        } else if only_build_failed(&first.output) {
            Mark::Builds(reason(&first.output))
        } else {
            Mark::Proven(reason(&first.output))
        }))
    }

    /// Makes a new copy after something was left behind, and makes sure that it helped.
    fn start_over(&mut self) -> Result<(), End> {
        self.renew()?;
        if !self.passes()? {
            return Err(End::Failed(
                "The check passed at first, but now it fails with every change in place, even in \
                 a new copy. When it fails it probably leaves something behind outside the \
                 project, such as a temporary file, a database or a running program. The marks \
                 made before this still hold."
                    .into(),
            ));
        }
        if !self.repeats && !self.passes()? {
            return Err(End::Failed(
                "The check passes only once in the same folder: it leaves something behind that \
                 makes the next run fail. Let the command clean that up first."
                    .into(),
            ));
        }
        self.repeats = true;
        Ok(())
    }

    /// Whether the check passes with the whole file of this part broken on purpose.
    fn passes_broken(&mut self, plan: &Plan) -> Result<bool, End> {
        self.renew_if_spoiled()?;
        plan.break_file()?;
        let ok = self.check()?.ok;
        plan.put_back()?;
        if !ok {
            self.spoiled = !self.check()?.ok;
        }
        Ok(ok)
    }
}

/// How to take one part out of the copy and put it back.
struct Plan {
    file: PathBuf,
    whole: Vec<u8>,
    permissions: std::fs::Permissions,
    /// The file without the part; `None`: no file.
    without: Option<String>,
}

impl Plan {
    fn take_out(&self) -> Result<(), String> {
        match &self.without {
            Some(text) => std::fs::write(&self.file, text),
            None => std::fs::remove_file(&self.file),
        }
        .map_err(|e| format!("{}: {e}", self.file.display()))
    }

    fn break_file(&self) -> Result<(), String> {
        std::fs::write(&self.file, BROKEN).map_err(|e| format!("{}: {e}", self.file.display()))
    }

    fn put_back(&self) -> Result<(), String> {
        std::fs::write(&self.file, &self.whole)
            .and_then(|()| std::fs::set_permissions(&self.file, self.permissions.clone()))
            .map_err(|e| format!("{}: {e}", self.file.display()))
    }
}

/// `folder` is the user's folder, `run_in` the same place inside the copy at `copy`.
fn plan(part: &Part, folder: &Path, run_in: &Path, copy: &Path) -> Result<Plan, String> {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let rel = part
        .path
        .strip_prefix(folder)
        .map(Path::to_path_buf)
        .or_else(|_| {
            canon(&part.path)
                .strip_prefix(canon(folder))
                .map(Path::to_path_buf)
        })
        .map_err(|_| "This file is outside the project folder.")?;
    if is_test_file(&rel) {
        return Err("This is a test itself.".into());
    }
    if is_prose(&rel) {
        return Err("This is text, which a check cannot judge.".into());
    }
    if part.hunk.as_ref().is_some_and(|h| h.lines.is_empty()) {
        return Err("Not text, or too large to take apart.".into());
    }
    if part.hunk.as_ref().is_some_and(|h| only_comments(&rel, h)) {
        return Err("Only comments or blank lines, which a check cannot judge.".into());
    }
    let file = run_in.join(&rel);
    if !file.exists() {
        let removed = |h: &Hunk| h.lines.iter().all(|l| l.starts_with('-'));
        if part.hunk.as_ref().is_some_and(removed) {
            return Err("The file was deleted, so there is nothing to take out.".into());
        }
        return Err("Git ignores this file, or it is gone.".into());
    }
    // A link in the project can lead out of the copy, to the user's own file.
    if !canon(&file).starts_with(canon(copy)) {
        return Err("This file is a link to a place outside the project.".into());
    }
    let read = |e: std::io::Error| format!("Could not be read: {e}");
    let whole = std::fs::read(&file).map_err(read)?;
    let permissions = std::fs::metadata(&file).map_err(read)?.permissions();
    let without = match &part.hunk {
        None => None,
        Some(h) => {
            let text = std::str::from_utf8(&whole).map_err(|_| "This is not a UTF-8 text file.")?;
            let without = h
                .revert_in(text)
                .map_err(|e| format!("Could not be taken out alone. {e}"))?;
            if rel.extension().is_some_and(|e| e == "rs") && in_rust_tests(text, &without) {
                return Err("This is a test itself.".into());
            }
            Some(without)
        }
    };
    Ok(Plan {
        file,
        whole,
        permissions,
        without,
    })
}

fn is_test_file(rel: &Path) -> bool {
    let in_test_folder = rel.parent().is_some_and(|p| {
        p.components().any(|c| {
            matches!(
                c.as_os_str().to_str(),
                Some("test" | "tests" | "__tests__" | "spec" | "specs" | "testdata" | "fixtures")
            )
        })
    });
    let name = rel
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let stem = name.split('.').next().unwrap_or("");
    in_test_folder
        || stem == "conftest"
        || stem == "tests"
        || stem.starts_with("test_")
        || stem.ends_with("_test")
        || stem.ends_with("_tests")
        || stem.ends_with("_spec")
        // PHPUnit goes by the class name: `UserTest.php`.
        || rel.to_string_lossy().ends_with("Test.php")
        || name.contains(".test.")
        || name.contains(".spec.")
}

pub(crate) fn is_prose(rel: &Path) -> bool {
    let ext = rel.extension().map(|e| e.to_string_lossy().to_lowercase());
    match ext.as_deref() {
        Some("md" | "markdown" | "txt" | "rst" | "adoc") => true,
        Some(_) => false,
        None => rel.file_name().is_some_and(|n| n == "LICENSE"),
    }
}

fn only_comments(rel: &Path, hunk: &Hunk) -> bool {
    let ext = rel.extension().map(|e| e.to_string_lossy().to_lowercase());
    let comment = match ext.as_deref() {
        Some(
            "rs" | "js" | "jsx" | "ts" | "tsx" | "go" | "c" | "h" | "cc" | "cpp" | "hpp" | "java"
            | "cs" | "kt" | "swift" | "dart" | "php" | "rt" | "blood",
        ) => "//",
        Some("py" | "rb" | "sh" | "toml" | "yml" | "yaml") => "#",
        _ => "",
    };
    let mut changed = hunk
        .lines
        .iter()
        .filter_map(|l| l.strip_prefix('+').or_else(|| l.strip_prefix('-')))
        .map(str::trim);
    if one_block_comment(
        ext.as_deref(),
        &changed.clone().collect::<Vec<_>>().join("\n"),
    ) {
        return true;
    }
    changed.all(|l| {
        // `#!` picks the program that runs a script; `//go:` and `// @ts-` steer tools.
        l.is_empty()
            || (!comment.is_empty()
                && l.starts_with(comment)
                && !l.starts_with("#!")
                && !l.starts_with("//go:")
                && !l.contains("@ts-")
                // Ends a `//` comment in PHP; what follows is output.
                && !l.contains("?>"))
    })
}

/// Whether `text` is a single `/* */` comment, or a Python string that stands alone (what a
/// module says about itself).
fn one_block_comment(ext: Option<&str>, text: &str) -> bool {
    let marks: &[(&str, &str)] = match ext {
        Some("py") => &[("\"\"\"", "\"\"\""), ("'''", "'''")],
        Some(
            "js" | "jsx" | "ts" | "tsx" | "go" | "c" | "h" | "cc" | "cpp" | "hpp" | "java" | "cs"
            | "kt" | "swift" | "dart" | "rs" | "css" | "scss",
        ) => &[("/*", "*/")],
        _ => &[],
    };
    let text = text.trim();
    marks.iter().any(|(open, close)| {
        text.strip_prefix(open)
            .and_then(|t| t.strip_suffix(close))
            .is_some_and(|t| !t.contains(close))
    })
}

/// Whether the change between `text` and `without` lies in the test module that Rust files
/// have at their end.
fn in_rust_tests(text: &str, without: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    let Some(tests) = lines.windows(2).position(|w| {
        w[0].starts_with("#[cfg(test)]")
            && (w[1].starts_with("mod ") || w[1].starts_with("pub(crate) mod "))
    }) else {
        return false;
    };
    let same = lines
        .iter()
        .zip(without.lines())
        .take_while(|(a, b)| *a == b)
        .count();
    let first = (same..lines.len()).find(|i| !lines[*i].trim().is_empty());
    first.is_some_and(|i| i >= tests)
}

/// Whether a failed check failed because something did not compile or load, with no sign of a
/// test that ran and failed. Goes by what the usual tools print; anything else counts as a test.
fn only_build_failed(output: &str) -> bool {
    const TEST: [&str; 11] = [
        "test result: failed",
        "error: test failed, to rerun",
        "--- fail",
        "failures=",
        "assertionerror",
        "err_assertion",
        "failing tests",
        "test failures",
        " failing",
        "failed!  - failed:",
        "fail [",
    ];
    const BUILD: [&str; 18] = [
        "could not compile",
        "error[e",
        "[build failed]",
        "[setup failed]",
        "error ts",
        "error cs",
        ": error:",
        "compilation failed",
        "compilation error",
        "syntaxerror",
        "modulenotfounderror",
        "importerror",
        "cannot find module",
        "err_module_not_found",
        "does not provide an export named",
        "failed to resolve import",
        "undefined reference to",
        "unresolved external symbol",
    ];
    let output = output.to_lowercase();
    let test_failed = output.lines().map(str::trim).any(|l| {
        TEST.iter().any(|t| l.contains(t))
            // pytest, and the totals of jest and vitest.
            || (l.starts_with("failed ") && l.contains("::"))
            || (l.starts_with("tests") && l.contains(" failed"))
    });
    !test_failed && BUILD.iter().any(|b| output.contains(b))
}

/// The lines of a failed check that say what failed, or its last ones if none seem to.
fn reason(output: &str) -> String {
    let telling: Vec<&str> = output
        .lines()
        .filter(|l| {
            let l = l.to_lowercase();
            ["fail", "error", "panicked"].iter().any(|w| l.contains(w))
                // A passing test about errors, and totals of zero.
                && !l.ends_with("ok") && !l.contains(" 0 fail")
        })
        .take(REASON_LINES)
        .collect();
    if telling.is_empty() {
        last_lines(output, REASON_LINES)
    } else {
        telling.join("\n")
    }
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Whether the command sets up packages itself; it must not do that through a link into the
/// user's folder.
fn installs(command: &str) -> bool {
    command
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| matches!(w, "install" | "ci" | "add" | "sync" | "update" | "i"))
}

/// Git ignores installed packages, so the copy has none: it borrows the folder's. Without
/// them (Windows may not allow the link) the first check fails and says why.
fn link_packages(from: &Path, to: &Path) {
    for name in ["node_modules", ".venv", "venv"] {
        let (src, dst) = (from.join(name), to.join(name));
        if !src.is_dir() || dst.exists() {
            continue;
        }
        if name == "node_modules" {
            link_entries(&src, &dst);
        } else {
            let _ = link(&src, &dst);
        }
    }
}

/// Where tools keep things for the next run inside `node_modules`.
const TOOL_CACHES: [&str; 6] = [
    ".cache",
    ".vite",
    ".vite-temp",
    ".vitest",
    ".parcel-cache",
    ".tmp",
];

/// A folder of its own with a link to each package. With one link for all of it, what a check
/// adds there would land in the user's folder. Caches start empty, plain files are copied.
fn link_entries(from: &Path, to: &Path) {
    let Ok(entries) = std::fs::read_dir(from) else {
        return;
    };
    if std::fs::create_dir(to).is_err() {
        return;
    }
    for e in entries.flatten() {
        let name = e.file_name();
        if TOOL_CACHES.iter().any(|c| name == *c) {
            continue;
        }
        let (src, dst) = (e.path(), to.join(&name));
        let done = if src.is_file() {
            std::fs::copy(&src, &dst).map(drop)
        } else {
            link(&src, &dst)
        };
        if done.is_err() && !src.is_file() {
            break;
        }
    }
}

fn link(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(src, dst);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_dir(src, dst);
}

/// The hidden copy, removed when dropped. A locked file beside it, naming the repository,
/// tells other running apps that it is in use and lets `clean_up` find what a crash left.
struct Copy {
    root: PathBuf,
    dir: PathBuf,
    lock: Option<File>,
}

impl Copy {
    fn make(data: &Path, root: &Path, commit: &str) -> Result<Self, String> {
        let all = data.join("proof");
        let failed = |e: std::io::Error| format!("{}: {e}", all.display());
        std::fs::create_dir_all(&all).map_err(failed)?;
        // Short names: build tools put many paths inside the copy into one variable, and
        // systems limit how long that can get.
        let mut n = 1;
        let (dir, mut lock) = loop {
            let dir = all.join(n.to_string());
            match File::create_new(dir.with_extension("lock")) {
                Ok(lock) if !dir.exists() => break (dir, lock),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(failed(e)),
            }
            n += 1;
        };
        lock.try_lock().map_err(|e| failed(e.into()))?;
        lock.write_all(root.to_string_lossy().as_bytes())
            .map_err(failed)?;
        let copy = Self {
            root: root.to_path_buf(),
            dir: dir.clone(),
            lock: Some(lock),
        };
        attempts::add_copy(root, &copy.dir, commit)?;
        Ok(copy)
    }

    /// Makes the copy anew in the same place, without anything that was left in it.
    fn renew(&self, commit: &str) -> Result<(), String> {
        attempts::remove_copy(&self.root, &self.dir)?;
        attempts::add_copy(&self.root, &self.dir, commit)
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = attempts::remove_copy(&self.root, &self.dir);
        // Windows cannot delete a file that is open.
        drop(self.lock.take());
        let _ = std::fs::remove_file(self.dir.with_extension("lock"));
    }
}

/// Removes copies left by an app that ended while checking.
pub fn clean_up(data: &Path) {
    let entries = std::fs::read_dir(data.join("proof"));
    for e in entries.into_iter().flatten().flatten() {
        let path = e.path();
        if path.extension().is_none_or(|e| e != "lock") {
            continue;
        }
        let Ok(mut lock) = File::options().read(true).write(true).open(&path) else {
            continue;
        };
        let mut root = String::new();
        // Empty: another app is just making it.
        if lock.try_lock().is_err() || lock.read_to_string(&mut root).is_err() || root.is_empty() {
            continue;
        }
        drop(Copy {
            root: root.into(),
            dir: path.with_extension(""),
            lock: Some(lock),
        });
    }
}

/// The file git calls `name` in `root`, with the separators of this system.
pub fn file_in(root: &Path, name: &str) -> PathBuf {
    name.split('/').fold(root.to_path_buf(), |p, n| p.join(n))
}

/// The parts of a git patch made at `root` (without renames). Functions written side by side are
/// told apart, as in what an agent's CLI reports.
pub fn parts_of_patch(patch: &str, root: &Path) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    // For each part whether its file is new.
    let mut new: Vec<bool> = Vec::new();
    let (mut created, mut in_hunk, mut path) = (false, false, None);
    for l in patch.lines() {
        if l.starts_with("diff --git ") {
            (created, in_hunk, path) = (false, false, None);
        } else if in_hunk && l.starts_with([' ', '+', '-']) {
            if let Some(Part { hunk: Some(h), .. }) = parts.last_mut() {
                h.lines.push(l.into());
            }
        } else if l.starts_with("new file") {
            created = true;
        } else if let Some(name) = l.strip_prefix("--- a/").or(l.strip_prefix("+++ b/")) {
            // Git ends a name that has spaces in it with a tab.
            path = Some(file_in(root, name.trim_end_matches('\t')));
        } else if let Some(path) = path.as_ref().filter(|_| l.starts_with("@@")) {
            in_hunk = true;
            new.push(created);
            parts.push(Part {
                path: path.clone(),
                hunk: Some(Hunk { lines: Vec::new() }),
            });
        }
    }
    let split = |(p, new): (Part, bool)| {
        let path = p.path;
        let hunks = match p.hunk {
            Some(h) if new => pieces_of_new(&path, h),
            Some(h) if !is_prose(&path) => h.split(),
            h => h.into_iter().collect(),
        };
        let whole = new && hunks.len() < 2;
        hunks.into_iter().map(move |h| Part {
            path: path.clone(),
            hunk: (!whole).then_some(h),
        })
    };
    parts.into_iter().zip(new).flat_map(split).collect()
}

/// The content of a new file, given as one hunk, as separate ones for each function, class or
/// other outermost block. Stays one if it could not be taken apart and undone piece by piece.
pub fn pieces_of_new(path: &Path, all: Hunk) -> Vec<Hunk> {
    if is_prose(path) {
        return vec![all];
    }
    let pieces = all.clone().split();
    let text = all.new_lines().join("\n");
    let alone = pieces.iter().all(|p| p.revert_in(&text).is_ok());
    if alone && without_parts(&text, &pieces, true) == Ok(None) {
        pieces
    } else {
        vec![all]
    }
}

/// The hunks of a new file after another edit to it: what the file holds now, in pieces. `None`
/// if the edit does not fit what is known of the file.
pub fn edited_new(path: &Path, hunks: &[Hunk], edit: &[Hunk]) -> Option<Vec<Hunk>> {
    if !hunks.iter().all(adds_only) {
        return None;
    }
    let lines: Vec<&str> = hunks.iter().flat_map(Hunk::new_lines).collect();
    let mut text = lines.join("\n");
    for h in edit {
        // Undoing the opposite of an edit makes it.
        let opposite = |l: &String| match l.strip_prefix('+') {
            Some(rest) => format!("-{rest}"),
            None => match l.strip_prefix('-') {
                Some(rest) => format!("+{rest}"),
                None => l.clone(),
            },
        };
        let lines = h.lines.iter().map(opposite).collect();
        text = Hunk { lines }.revert_in(&text).ok()?;
    }
    if text.trim().is_empty() {
        return None;
    }
    let lines = text.split('\n').map(|l| format!("+{l}")).collect();
    Some(pieces_of_new(path, Hunk { lines }))
}

/// Whether the hunk only adds lines and names no others, as the pieces of a new file do.
pub fn adds_only(h: &Hunk) -> bool {
    !h.lines.is_empty() && h.lines.iter().all(|l| l.starts_with('+'))
}

/// What the agent is asked when the user wants a loose part proven.
pub fn prove_prompt(rel: &str, part: &Part, command: &str) -> String {
    const MAX: usize = 150;
    let what = match &part.hunk {
        None => {
            format!("The new file `{rel}` can be deleted and the project's check still passes.")
        }
        Some(h) => {
            let mut lines: Vec<&str> = h.lines.iter().take(MAX).map(String::as_str).collect();
            if h.lines.len() > MAX {
                lines.push("…");
            }
            let text = lines.join("\n");
            let fence = if text.contains("```") { "`````" } else { "```" };
            format!(
                "This change to `{rel}` can be taken out and the project's check still passes:\n\n\
                 {fence}diff\n{text}\n{fence}"
            )
        }
    };
    format!(
        "{what}\n\nThe check is `{command}`. Write a test, run by that check, that fails without \
         this change and passes with it. Test what the change does for the program, not its \
         wording. Do not change the code itself. Whether it fails without the change is checked \
         for you afterwards, so do not try that yourself. If a test makes no sense here, write \
         none and say why in one or two sentences."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn hunk(lines: &[&str]) -> Hunk {
        Hunk {
            lines: lines.iter().map(|l| l.to_string()).collect(),
        }
    }

    fn part(path: PathBuf, lines: &[&str]) -> Part {
        Part {
            path,
            hunk: Some(hunk(lines)),
        }
    }

    fn project(tag: &str, files: &[(&str, &str)]) -> (PathBuf, PathBuf) {
        let d =
            std::env::temp_dir().join(format!("sennit-test-proof-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let ok = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status();
        assert!(ok.unwrap().success());
        for (name, text) in files {
            let p = repo.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        (d, repo)
    }

    fn marks(job: &Job, stop: &AtomicBool) -> (Result<(), String>, Vec<Mark>) {
        let mut marks = vec![Mark::Waiting; job.parts.len()];
        let r = run(job, stop, |i, m| marks[i] = m);
        (r, marks)
    }

    fn worktrees(repo: &Path) -> usize {
        let out = Command::new("git")
            .args(["worktree", "list"])
            .current_dir(repo)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).lines().count()
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn each_part_is_judged_alone_and_nothing_of_the_user_changes() {
        let code = "used\nmid1\nmid2\nmid3\nunused\n";
        let (d, repo) = project(
            "flow",
            &[
                ("app.sh", code),
                ("needed.sh", "x\n"),
                ("extra.sh", "x\n"),
                ("README.md", "hello\n"),
                (".gitignore", "node_modules\n"),
                ("node_modules/pkg", "x"),
            ],
        );
        let job = Job {
            data: d.join("data"),
            folder: repo.clone(),
            command: "grep used app.sh | grep -qv un && test -f needed.sh && test -f node_modules/pkg || { echo broken; false; }".into(),
            parts: vec![
                part(repo.join("app.sh"), &["+used", " mid1"]),
                part(repo.join("app.sh"), &[" mid3", "+unused"]),
                Part {
                    path: repo.join("needed.sh"),
                    hunk: None,
                },
                Part {
                    path: repo.join("extra.sh"),
                    hunk: None,
                },
                part(repo.join("README.md"), &["+hello"]),
                part(repo.join("app.sh"), &["+gone since"]),
                part(d.join("elsewhere.sh"), &["+x"]),
            ],
        };
        let (r, m) = marks(&job, &AtomicBool::new(false));
        r.unwrap();
        assert_eq!(m[0], Mark::Proven("broken".into()));
        assert_eq!(m[1], Mark::Loose);
        assert_eq!(m[2], Mark::Proven("broken".into()));
        assert_eq!(m[3], Mark::Unread, "nothing reads this file at all");
        assert!(
            m[4..].iter().all(|m| matches!(m, Mark::Unknown(_))),
            "{m:?}"
        );

        assert_eq!(std::fs::read_to_string(repo.join("app.sh")).unwrap(), code);
        assert!(repo.join("node_modules/pkg").exists());
        assert_eq!(worktrees(&repo), 1);
        let left = std::fs::read_dir(d.join("data/proof")).unwrap().flatten();
        assert!(left.into_iter().all(|e| e.file_name() == "tmp"));
        let _ = std::fs::remove_dir_all(d);
    }

    /// The parts of what changed in `repo` since `base`, as git tells it.
    fn parts_since(repo: &Path, base: &str) -> Vec<Part> {
        let scratch = std::env::temp_dir().join(format!("sennit-since-{}", std::process::id()));
        let changes = attempts::changes(repo, base, &scratch).unwrap();
        let _ = std::fs::remove_dir_all(scratch);
        parts_of_patch(&changes.patch, repo)
    }

    #[core::prelude::v1::test]
    fn a_patch_falls_into_parts() {
        let patch = "\
diff --git a/src/a b.py b/src/a b.py
index 1..2 100644
--- a/src/a b.py\t
+++ b/src/a b.py\t
@@ -1,2 +1,7 @@
 x = 1
--- old
+++ new
+
+def one():
+    pass
+
+def two():
+    pass
\\ No newline at end of file
@@ -20 +25 @@ def later():
-a
+b
diff --git a/new.py b/new.py
new file mode 100644
--- /dev/null
+++ b/new.py
@@ -0,0 +1,2 @@
+one
+two
diff --git a/gone.py b/gone.py
deleted file mode 100644
--- a/gone.py
+++ /dev/null
@@ -1 +0,0 @@
-x
diff --git a/pic.png b/pic.png
index 1..2 100644
GIT binary patch
literal 3
Kcmb
";
        let parts = parts_of_patch(patch, Path::new("/p"));
        let seen: Vec<(&Path, usize)> = parts
            .iter()
            .map(|p| {
                let lines = p.hunk.as_ref().map_or(0, |h| h.lines.len());
                (p.path.as_path(), lines)
            })
            .collect();
        // As paths: Windows has its own separators.
        let p = Path::new;
        assert_eq!(
            seen[..2].iter().map(|s| s.0).collect::<Vec<_>>(),
            [p("/p/src/a b.py"); 2]
        );
        assert!(seen.contains(&(p("/p/src/a b.py"), 2)), "{seen:?}");
        assert!(
            seen.contains(&(p("/p/new.py"), 0)),
            "a new file is one part"
        );
        assert!(seen.contains(&(p("/p/gone.py"), 1)));
        assert!(!seen
            .iter()
            .any(|(p, _)| p.ends_with("pic.png") || p.ends_with("null")));
    }

    const NEW_FILE: &str =
        "\"\"\"Prices.\"\"\"\n\nRATE = 2\n\n\ndef used(a):\n    return a * RATE\n\n\n\
                            def unused(a):\n    b = a\n\n    return b\n";

    fn added(text: &str) -> Hunk {
        Hunk {
            lines: text.lines().map(|l| format!("+{l}")).collect(),
        }
    }

    #[core::prelude::v1::test]
    fn a_new_file_falls_into_pieces_that_add_up_to_it() {
        let py = Path::new("shop.py");
        let pieces = pieces_of_new(py, added(NEW_FILE));
        assert_eq!(pieces.len(), 4, "{pieces:?}");
        let lines: Vec<&str> = pieces.iter().flat_map(Hunk::new_lines).collect();
        assert_eq!(lines, NEW_FILE.lines().collect::<Vec<_>>());
        assert!(only_comments(py, &pieces[0]), "a module's own words");
        assert!(!only_comments(py, &pieces[1]));

        let one = |path: &str, text: &str| pieces_of_new(Path::new(path), added(text)).len();
        assert_eq!(one("notes.md", "a\n\nb\n"), 1);
        assert_eq!(one("a.py", "def f():\n    pass\n"), 1);
        // The same block twice cannot be told apart.
        assert_eq!(one("a.sh", "echo a\n\necho b\n\necho a\n\necho b\n"), 1);

        let patch = format!(
            "diff --git a/shop.py b/shop.py\nnew file mode 100644\n--- /dev/null\n+++ b/shop.py\n\
             @@ -0,0 +1,13 @@\n{}\n",
            added(NEW_FILE).lines.join("\n")
        );
        let parts = parts_of_patch(&patch, Path::new("/p"));
        let hunks: Vec<_> = parts.into_iter().filter_map(|p| p.hunk).collect();
        assert_eq!(hunks, pieces);
    }

    #[core::prelude::v1::test]
    fn a_later_edit_of_a_new_file_becomes_part_of_its_pieces() {
        let py = Path::new("shop.py");
        let pieces = pieces_of_new(py, added(NEW_FILE));
        let edit = hunk(&["     b = a", " ", "-    return b", "+    return b + 1"]);
        let now = edited_new(py, &pieces, std::slice::from_ref(&edit)).unwrap();
        let text = NEW_FILE.replace("return b", "return b + 1");
        assert_eq!(now, pieces_of_new(py, added(&text)));
        assert!(now.iter().all(adds_only));
        assert_eq!(now[..3], pieces[..3]);

        assert_eq!(edited_new(py, &now, &[edit]), None, "does not fit any more");
        assert_eq!(edited_new(py, &[hunk(&["-a", "+b"])], &[]), None);
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn the_functions_of_a_new_file_are_judged_one_by_one() {
        let (d, repo) = project("pieces", &[("shop.py", NEW_FILE), ("other.py", NEW_FILE)]);
        let pieces = pieces_of_new(Path::new("shop.py"), added(NEW_FILE));
        let parts = |name: &str| -> Vec<Part> {
            let hunks = pieces.iter().cloned();
            hunks
                .map(|h| Part {
                    path: repo.join(name),
                    hunk: Some(h),
                })
                .collect()
        };
        let log = d.join("runs");
        let job = Job {
            data: d.join("data"),
            folder: repo.clone(),
            command: format!(
                "echo x >> '{}'; ! grep -q broken shop.py && grep -q 'def used' shop.py && \
                 grep -q RATE.= shop.py",
                log.display()
            ),
            parts: [parts("shop.py"), parts("other.py")].concat(),
        };
        let (r, m) = marks(&job, &AtomicBool::new(false));
        r.unwrap();
        assert!(
            matches!(
                &m[..4],
                [
                    Mark::Unknown(_),
                    Mark::Proven(_),
                    Mark::Proven(_),
                    Mark::Loose
                ]
            ),
            "{m:?}"
        );
        assert!(m[5..].iter().all(|m| *m == Mark::Unread), "{m:?}");
        // Once as it is, three for each proven part, one for the loose one. Of the file nothing
        // reads two parts and the broken one, not the third part.
        let runs = std::fs::read_to_string(&log).unwrap().lines().count();
        assert_eq!(runs, 1 + 2 * 3 + 1 + 3);
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn what_a_check_adds_to_node_modules_stays_in_the_copy() {
        let (d, repo) = project(
            "modules",
            &[
                ("a.sh", "one\n"),
                (".gitignore", "node_modules\n"),
                ("node_modules/pkg/index.js", "x"),
                ("node_modules/.cache/old", "x"),
                ("node_modules/.package-lock.json", "{}"),
            ],
        );
        let nm = "node_modules";
        let job = Job {
            data: d.join("data"),
            folder: repo.clone(),
            command: format!(
                "test -f {nm}/pkg/index.js && test ! -e {nm}/.cache/old && mkdir -p {nm}/.cache \
                 {nm}/.vite && echo hi > {nm}/.cache/new && echo hi > {nm}/.package-lock.json && \
                 grep -q one a.sh"
            ),
            parts: vec![part(repo.join("a.sh"), &["+one"])],
        };
        let (r, m) = marks(&job, &AtomicBool::new(false));
        r.unwrap();
        assert!(matches!(m[0], Mark::Proven(_)), "{m:?}");
        let mine = repo.join(nm);
        assert!(!mine.join(".cache/new").exists() && !mine.join(".vite").exists());
        assert!(mine.join(".cache/old").exists() && mine.join("pkg/index.js").exists());
        let lock = std::fs::read_to_string(mine.join(".package-lock.json")).unwrap();
        assert_eq!(lock, "{}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[core::prelude::v1::test]
    fn deleted_and_unreadable_files_say_why_they_are_not_judged() {
        let (d, repo) = project("unreadable", &[("pic.bin", "x")]);
        let why = |p: Part| plan(&p, &repo, &repo, &repo).err().unwrap();
        let gone = why(part(repo.join("gone.py"), &["-a", "-b"]));
        assert!(gone.contains("was deleted"), "{gone}");
        let binary = why(part(repo.join("pic.bin"), &[]));
        assert!(binary.contains("Not text"), "{binary}");
        let _ = std::fs::remove_dir_all(d);
    }

    /// Tries it on a real project and prints the marks, for example on this one:
    /// `SENNIT_PROOF_REPO=$PWD SENNIT_PROOF_BASE=HEAD~1 SENNIT_PROOF_CHECK="cargo test -p agents"
    /// cargo test -p ui a_real_project -- --ignored --nocapture`
    #[core::prelude::v1::test]
    #[ignore = "needs a project; builds and checks it once per change"]
    fn a_real_project() {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
        let repo = PathBuf::from(var("SENNIT_PROOF_REPO"));
        let parts = parts_since(&repo, &var("SENNIT_PROOF_BASE"));
        let data = std::env::temp_dir().join(format!("sennit-test-real-{}", std::process::id()));
        let before = worktrees(&repo);
        let job = Job {
            data: data.clone(),
            folder: repo.clone(),
            command: var("SENNIT_PROOF_CHECK"),
            parts,
        };
        let begun = Instant::now();
        let mut marks = vec![Mark::Waiting; job.parts.len()];
        let r = run(&job, &AtomicBool::new(false), |i, m| {
            if !matches!(m, Mark::Checking | Mark::Waiting) {
                let p = &job.parts[i];
                let changed = p.hunk.iter().flat_map(|h| &h.lines);
                let first = changed.clone().find(|l| l.len() > 1 && !l.starts_with(' '));
                println!(
                    "{:>4}s  {}\n       {}\n       {m:?}",
                    begun.elapsed().as_secs(),
                    p.path.strip_prefix(&repo).unwrap_or(&p.path).display(),
                    first.map_or("(new file)", String::as_str)
                );
            }
            marks[i] = m;
        });
        r.unwrap();
        assert!(!marks.contains(&Mark::Waiting) && !marks.contains(&Mark::Checking));
        assert_eq!(worktrees(&repo), before);
        let _ = std::fs::remove_dir_all(data);
    }

    /// Cargo decides by file times what to build again, so edits in quick succession count.
    #[core::prelude::v1::test]
    #[ignore = "builds a small crate with cargo: cargo test -p ui proof:: -- --ignored"]
    fn cargo_notices_every_part() {
        let code = "pub fn a() -> u8 {\n    1\n}\n// x\n// x\npub fn b() -> u8 {\n    2\n}\n\
                    #[test]\nfn t() {\n    assert_eq!(a(), 1);\n}\n";
        let (d, repo) = project(
            "cargo",
            &[
                (
                    "Cargo.toml",
                    "[package]\nname = \"x\"\nedition = \"2021\"\n[workspace]\n",
                ),
                ("src/lib.rs", code),
            ],
        );
        let lib = repo.join("src/lib.rs");
        let a = part(lib.clone(), &[" pub fn a() -> u8 {", "-    7", "+    1"]);
        // Taking this out leaves the test without the function it calls.
        let gone = part(lib.clone(), &["+pub fn a() -> u8 {", "+    1", "+}"]);
        let b = part(lib, &[" pub fn b() -> u8 {", "-    7", "+    2"]);
        let job = Job {
            data: d.join("data"),
            folder: repo,
            command: "cargo test --offline".into(),
            parts: vec![b.clone(), a.clone(), b, a, gone],
        };
        let (r, m) = marks(&job, &AtomicBool::new(false));
        r.unwrap();
        let proven = |m: &Mark| matches!(m, Mark::Proven(_));
        assert_eq!(
            m.iter().map(proven).collect::<Vec<_>>(),
            [false, true, false, true, false]
        );
        assert!(matches!(m[4], Mark::Builds(_)), "{:?}", m[4]);
        assert_eq!(m[0], Mark::Loose);
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn a_failing_check_or_a_stop_gives_no_marks() {
        let (d, repo) = project("bad", &[("a.sh", "one\n")]);
        let mut job = Job {
            data: d.join("data"),
            folder: repo.clone(),
            command: "echo why; false".into(),
            parts: vec![part(repo.join("a.sh"), &["+one"])],
        };
        let (r, m) = marks(&job, &AtomicBool::new(false));
        assert!(r.unwrap_err().ends_with("why"));
        assert_eq!(m, [Mark::Waiting]);

        // Stopped while a part is out: a check that was cut off proves nothing.
        job.command = "grep -q one a.sh || sleep 30".into();
        let stop = AtomicBool::new(false);
        let begun = Instant::now();
        let mut seen = Vec::new();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(1500));
                stop.store(true, Ordering::Relaxed);
            });
            run(&job, &stop, |_, m| seen.push(m)).unwrap();
        });
        assert!(begun.elapsed() < Duration::from_secs(20));
        assert!(seen.iter().all(|m| *m == Mark::Checking), "{seen:?}");
        assert_eq!(worktrees(&repo), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn a_link_out_of_the_project_is_never_written_through() {
        let (d, repo) = project("link", &[("a.sh", "x\n")]);
        std::fs::write(d.join("mine.sh"), "one\n").unwrap();
        std::os::unix::fs::symlink(d.join("mine.sh"), repo.join("l.sh")).unwrap();
        let job = Job {
            data: d.join("data"),
            folder: repo.clone(),
            command: "true".into(),
            parts: vec![part(repo.join("l.sh"), &["+one"])],
        };
        let (r, m) = marks(&job, &AtomicBool::new(false));
        r.unwrap();
        assert!(
            matches!(&m[0], Mark::Unknown(w) if w.contains("link")),
            "{m:?}"
        );
        assert_eq!(std::fs::read_to_string(d.join("mine.sh")).unwrap(), "one\n");
        let _ = std::fs::remove_dir_all(d);
    }

    #[core::prelude::v1::test]
    fn copies_of_a_crashed_app_are_removed_and_ones_in_use_are_not() {
        let (d, repo) = project("crash", &[("a.txt", "x\n")]);
        let data = d.join("data");
        let base = attempts::snapshot(&repo, &d.join("tmp")).unwrap();
        let mut crashed = Copy::make(&data, &repo, &base).unwrap();
        let used = Copy::make(&data, &repo, &base).unwrap();
        drop(crashed.lock.take());
        let gone = crashed.dir.clone();
        std::mem::forget(crashed);
        // A program another test starts at this moment holds a copy of the lock until it runs.
        for _ in 0..100 {
            clean_up(&data);
            if !gone.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!gone.exists() && !gone.with_extension("lock").exists());
        assert!(used.dir.join("a.txt").exists());
        drop(used);
        assert_eq!(worktrees(&repo), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[core::prelude::v1::test]
    fn tests_text_and_comments_are_not_judged() {
        for p in [
            "tests/a.rs",
            "src/__tests__/a.js",
            "src/a.test.ts",
            "pkg/a_test.go",
            "test_a.py",
            "src/UserTest.php",
        ] {
            assert!(is_test_file(Path::new(p)), "{p}");
        }
        for p in [
            "src/latest.rs",
            "src/contest.py",
            "src/attest.go",
            "src/latest.php",
        ] {
            assert!(!is_test_file(Path::new(p)), "{p}");
        }
        let rs = Path::new("a.rs");
        assert!(only_comments(rs, &hunk(&["-// a", "+// b", "+", " code"])));
        assert!(!only_comments(rs, &hunk(&["+#[cfg(unix)]"])));
        assert!(!only_comments(Path::new("a.sh"), &hunk(&["+#!/bin/sh"])));
        assert!(!only_comments(Path::new("a.html"), &hunk(&["+// b"])));
        let php = Path::new("a.php");
        assert!(only_comments(php, &hunk(&["-// a", "+// b"])));
        assert!(!only_comments(php, &hunk(&["+// b ?><p>shown</p>"])));
        assert!(!only_comments(php, &hunk(&["+#[Route('/')]"])));

        let text = "fn a() {}\nfn b() {}\n\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n";
        assert!(in_rust_tests(text, &text.replace("    fn t() {}\n", "")));
        assert!(in_rust_tests(text, "fn a() {}\nfn b() {}\n"));
        assert!(!in_rust_tests(text, &text.replace("fn b() {}\n", "")));
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn nothing_stays_behind_when_the_attempt_goes_during_its_check() {
        let (d, repo) = project("gone", &[("app.sh", "used\n")]);
        let base = attempts::snapshot(&repo, &d.join("tmp")).unwrap();
        let attempt = d.join("attempt");
        attempts::add_copy(&repo, &attempt, &base).unwrap();
        let job = Job {
            data: d.join("data"),
            folder: attempt.clone(),
            command: format!("rm -rf '{}'; grep used app.sh", attempt.display()),
            parts: vec![part(attempt.join("app.sh"), &["+used"])],
        };
        let (r, marks) = marks(&job, &AtomicBool::new(false));
        assert_eq!(r, Ok(()));
        assert!(matches!(marks[0], Mark::Proven(_)), "{marks:?}");
        assert_eq!(worktrees(&repo), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn a_check_that_fails_now_and_then_proves_nothing() {
        let (d, repo) = project("flaky", &[("a.sh", "one\n")]);
        // Fails once while the part is out, then passes.
        let command = "grep -q one a.sh || test -f seen || { touch seen; false; }";
        let job = Job {
            data: d.join("data"),
            folder: repo.clone(),
            command: command.into(),
            parts: vec![part(repo.join("a.sh"), &["+one"])],
        };
        let (r, m) = marks(&job, &AtomicBool::new(false));
        r.unwrap();
        assert!(
            matches!(&m[0], Mark::Unknown(w) if w.contains("once")),
            "{m:?}"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    /// A failing test often skips its own cleaning up.
    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn what_a_failed_check_leaves_behind_does_not_spoil_other_marks() {
        let (d, repo) = project(
            "left",
            &[
                ("a.sh", "one\n"),
                ("b.sh", "x\ntwo\n"),
                ("c.sh", "three\n"),
                (".gitignore", "db\nnode_modules\n"),
                ("node_modules/pkg", "x"),
            ],
        );
        let test = "grep -q x b.sh && grep -q one a.sh && grep -q three c.sh";
        let mut job = Job {
            data: d.join("data"),
            folder: repo.clone(),
            command: format!("test -f node_modules/pkg && mkdir db && {test} && rmdir db"),
            parts: vec![
                part(repo.join("a.sh"), &["+one"]),
                part(repo.join("b.sh"), &["+two"]),
                part(repo.join("c.sh"), &["+three"]),
            ],
        };
        let (r, m) = marks(&job, &AtomicBool::new(false));
        r.unwrap();
        assert!(
            matches!(&m[..], [Mark::Proven(_), Mark::Loose, Mark::Proven(_)]),
            "{m:?}"
        );
        assert!(repo.join("node_modules/pkg").exists());

        // Left outside the copy, where a new copy does not help.
        let db = d.join("db").display().to_string();
        job.command = format!("mkdir '{db}' && {test} && rmdir '{db}'");
        let (r, m) = marks(&job, &AtomicBool::new(false));
        assert!(r.unwrap_err().contains("outside the project"));
        assert!(!m.iter().any(|m| matches!(m, Mark::Proven(_))), "{m:?}");

        job.command = format!("mkdir db && {test}");
        let (r, m) = marks(&job, &AtomicBool::new(false));
        assert!(r.unwrap_err().contains("only once"));
        assert!(!m.iter().any(|m| matches!(m, Mark::Proven(_))), "{m:?}");
        assert_eq!(worktrees(&repo), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    /// Linked packages can lead back to the user's folder (npm workspaces, `pip install -e`).
    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn a_check_that_never_reads_the_copy_calls_nothing_loose() {
        let (d, repo) = project(
            "linked",
            &[
                ("lib/a.sh", "one\n"),
                ("b.sh", "one\ntwo\n"),
                (".gitignore", "node_modules\n"),
            ],
        );
        std::fs::create_dir(repo.join("node_modules")).unwrap();
        std::os::unix::fs::symlink("../lib", repo.join("node_modules/lib")).unwrap();
        let mut job = Job {
            data: d.join("data"),
            folder: repo.clone(),
            command: "grep -q one node_modules/lib/a.sh && grep -q one b.sh".into(),
            parts: vec![
                part(repo.join("lib/a.sh"), &["+one"]),
                part(repo.join("b.sh"), &["+two"]),
            ],
        };
        let (r, m) = marks(&job, &AtomicBool::new(false));
        r.unwrap();
        assert_eq!(m, [Mark::Unread, Mark::Loose]);

        // A pipe hides that the check failed.
        job.command = "grep one b.sh | cat".into();
        let (r, m) = marks(&job, &AtomicBool::new(false));
        r.unwrap();
        assert_eq!(m, [Mark::Unread, Mark::Unread]);
        assert_eq!(
            std::fs::read_to_string(repo.join("lib/a.sh")).unwrap(),
            "one\n"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[core::prelude::v1::test]
    fn a_failed_build_is_told_from_a_failed_test() {
        for build in [
            "error[E0425]: cannot find function `a`\nerror: could not compile `x` (lib test)",
            "# x\n./a.go:3:2: undefined: b\nFAIL\tx [build failed]\nFAIL",
            "src/a.ts(1,2): error TS2304: Cannot find name 'b'.",
            "ERROR: test_a (unittest.loader._FailedTest.test_a)\nImportError: Failed to import \
             test module: test_a\nFAILED (errors=1)",
            "ERROR tests/test_a.py\n1 error in 0.05s\nE   ModuleNotFoundError: No module named 'a'",
            "\u{25cf} Test suite failed to run\n  Cannot find module './a'\nTests:       0 total",
            "main.c:3:5: error: call to undeclared function 'f'",
        ] {
            assert!(only_build_failed(build), "{build}");
        }
        for test in [
            "test adds ... FAILED\ntest result: FAILED. 1 passed; 1 failed",
            "--- FAIL: TestA (0.00s)\nFAIL\ty [build failed]",
            "ImportError: x\nFAILED (failures=1, errors=1)",
            "FAILED tests/test_a.py::test_a - ImportError: cannot import name 'b'",
            "Cannot find module './a'\nTests:       1 failed, 2 passed, 3 total",
            "NameError: name 'b' is not defined\nFAILED (errors=1)",
            "broken",
        ] {
            assert!(!only_build_failed(test), "{test}");
        }
    }

    #[core::prelude::v1::test]
    fn the_reason_names_what_failed() {
        let cargo = "test errors_are_shown ... ok\ntest adds ... FAILED\n\
                     test result: FAILED. 1 passed; 1 failed\n     Running a\n     Running b";
        assert_eq!(
            reason(cargo),
            "test adds ... FAILED\ntest result: FAILED. 1 passed; 1 failed"
        );
        assert_eq!(reason("one\ntwo"), "one\ntwo");
    }

    #[core::prelude::v1::test]
    fn commands_that_install_packages_are_recognised() {
        assert!(installs("npm ci && npm test"));
        assert!(installs("pnpm install; pnpm test"));
        assert!(!installs("npm test"));
        assert!(!installs("cargo test --workspace"));
    }
}
