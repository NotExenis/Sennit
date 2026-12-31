//! Carries out what Claude does on a server: its commands, and the files it reads and writes there.
//! Everything goes through the SSH connection of the open folder. Nothing here ever falls back to
//! this computer; only `pane:` paths, the files of programs for the pane, are here.
use crate::{apply_code, encoding};
use agents::server::{
    Answering, Search, ServerAnswer, ServerCall, ServerHost, ServerTools, LOST, PANE_PATH,
};
use agents::{FileChange, Hunk};
use base64::Engine as _;
use remote::{End, Facts, FileStamp, Job, Output, RemoteError, Session};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{watch, Semaphore};

/// How much of a command's output Claude gets.
const OUTPUT: usize = 30_000;
/// How much of a file it gets at once, and of each line.
const READ: usize = 100_000;
const LINE: usize = 2_000;
/// The largest file it can read or change.
const MAX_FILE: u64 = 10 * 1024 * 1024;
/// A server allows only so many sessions on one connection (usually 10), and the terminal and
/// the file tree need some too.
const AT_ONCE: usize = 4;
const IN_BACKGROUND: usize = 3;
/// How long a search may take.
const SEARCHING: Duration = Duration::from_secs(60);
/// How many files a search by name gives.
const MAX_FOUND: usize = 200;
/// Texts larger than this together are not compared line by line.
const MAX_COMPARED: usize = 400 * 1024;
/// Folders that are never searched.
const SKIP: [&str; 5] = [".git", "target", "node_modules", "__pycache__", ".venv"];

/// A command in the background.
struct Shell {
    out: Arc<Mutex<Output>>,
    end: watch::Receiver<Option<String>>,
    task: tokio::task::AbortHandle,
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub struct Host {
    session: Arc<Session>,
    folder: String,
    path: String,
    /// The files as Claude last saw them.
    seen: Mutex<HashMap<String, FileStamp>>,
    turns: Semaphore,
    shells: Mutex<(usize, HashMap<String, Shell>)>,
    /// The programs for the pane it may change: their names and folders on this computer.
    panes: PaneFolders,
}

/// Names of programs for the pane and their folders. More can come while a run goes on.
pub type PaneFolders = Arc<Mutex<Vec<(String, PathBuf)>>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Single quotes for `sh`.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Looks at the server, and makes the tools for a run there. An error if it cannot be reached.
pub async fn connect(
    session: Arc<Session>,
    folder: String,
    panes: PaneFolders,
) -> Result<(ServerTools, Facts), String> {
    let facts = session.facts(&folder).await.map_err(|e| e.to_string())?;
    let label = session.label();
    let host = Host {
        session,
        folder: folder.clone(),
        path: facts.path.clone(),
        seen: Mutex::default(),
        turns: Semaphore::new(AT_ONCE),
        shells: Mutex::default(),
        panes,
    };
    let tools = ServerTools {
        label,
        folder,
        system: facts.system.clone(),
        user: facts.user.clone(),
        machine: facts.host.clone(),
        notes: facts.notes.clone(),
        host: Arc::new(host),
    };
    Ok((tools, facts))
}

/// Copies a file of this computer to the server, where only the user can read it. Returns its path.
pub async fn upload(session: &Session, file: &Path) -> Result<String, String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let failed = |e: String| format!("“{name}” could not be attached: {e}");
    let size = tokio::fs::metadata(file).await.map(|m| m.len());
    if size.map_err(|e| failed(e.to_string()))? > MAX_FILE {
        return Err(failed("it is larger than 10 MB".into()));
    }
    let bytes = tokio::fs::read(file).await;
    let bytes = bytes.map_err(|e| failed(e.to_string()))?;
    let home = session.home().await.map_err(|e| failed(e.to_string()))?;
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    // In a folder of its own, so that it keeps its name.
    let folder = format!("{home}/.cache/sennit/attachments/{time}");
    let path = format!("{folder}/{name}");
    let made = session.create_private_dirs(&folder).await;
    made.map_err(|e| failed(e.to_string()))?;
    let done = session.write_new_file(&path, &bytes).await;
    done.map(|_| path).map_err(|e| failed(e.to_string()))
}

impl ServerHost for Host {
    fn call(self: Arc<Self>, call: ServerCall) -> Answering {
        Box::pin(async move { self.answer(call).await.unwrap_or_else(ServerAnswer::error) })
    }
}

/// An error is what Claude hears of it.
type Answer = Result<ServerAnswer, String>;

fn no(why: impl Into<String>) -> String {
    why.into()
}

/// What Claude hears of a failure.
fn failed(e: RemoteError) -> String {
    match e {
        RemoteError::NotConnected(why) => no(format!(
            "{LOST} ({why}) Nothing was run on the user's own computer instead. Call no more tools \
             of the server, and tell the user to reconnect."
        )),
        RemoteError::Conflict => {
            no("The file changed on the server meanwhile, so nothing was written. Read it again.")
        }
        RemoteError::TooLarge => {
            no("The file is too large to take as a whole. Use head, tail, grep or sed with Bash.")
        }
        RemoteError::Failed(why) if why == "not a regular file" => {
            no("There is no such file (or it is a folder).")
        }
        e => no(e.to_string()),
    }
}

fn how_it_ended(end: End, limit: Duration) -> Option<String> {
    match end {
        End::Exit(0) => None,
        End::Exit(n) => Some(format!("[exit code {n}]")),
        End::TimedOut => Some(format!(
            "[ended by the time limit of {} s, with everything it started]",
            limit.as_secs()
        )),
        End::TooMuch => Some("[ended because it wrote too much]".into()),
    }
}

/// `text` with a note after it.
fn with_note(text: String, note: Option<String>) -> String {
    match note {
        Some(note) if text.trim().is_empty() => note,
        Some(note) => format!("{}\n{note}", text.trim_end_matches('\n')),
        None if text.trim().is_empty() => "(no output)".into(),
        None => text,
    }
}

/// The change from `old` (`None`: there was no file) to `new`.
fn change(path: &str, old: Option<&str>, new: &str) -> FileChange {
    let lines: Vec<String> = match old {
        None => new.lines().map(|l| format!("+{l}")).collect(),
        Some(old) if old.len() + new.len() > MAX_COMPARED => Vec::new(),
        Some(old) => apply_code::patch("file", old, new)
            .lines()
            .skip_while(|l| !l.starts_with("@@ "))
            .skip(1)
            .map(str::to_owned)
            .collect(),
    };
    FileChange {
        path: path.into(),
        original: old.map(str::to_owned),
        created: old.is_none(),
        hunks: if old.is_none() && !lines.is_empty() {
            vec![Hunk {
                lines: lines.clone(),
            }]
        } else {
            hunks(&lines)
        },
        diff: lines,
    }
}

/// The parts of a difference that lie apart, each with up to three unchanged lines around it.
fn hunks(lines: &[String]) -> Vec<Hunk> {
    const AROUND: usize = 3;
    let changed: Vec<usize> = (0..lines.len())
        .filter(|i| !lines[*i].starts_with(' '))
        .collect();
    let mut parts: Vec<(usize, usize)> = Vec::new();
    for i in changed {
        match parts.last_mut() {
            Some((_, to)) if i <= *to + 2 * AROUND + 1 => *to = i,
            _ => parts.push((i, i)),
        }
    }
    parts
        .into_iter()
        .map(|(from, to)| Hunk {
            lines: lines[from.saturating_sub(AROUND)..(to + AROUND + 1).min(lines.len())].to_vec(),
        })
        .collect()
}

/// A file as Claude sees it.
fn numbered(text: &str, from: usize, count: usize) -> String {
    if text.is_empty() {
        return "(the file is empty)".into();
    }
    let all = text.lines().count();
    if from > all {
        return format!("(the file has only {all} lines)");
    }
    let mut out = String::new();
    let mut next = from;
    for line in text.lines().skip(from - 1).take(count) {
        if out.len() > READ {
            break;
        }
        let cut: String = line.chars().take(LINE).collect();
        let more = if cut.len() < line.len() { "…" } else { "" };
        out.push_str(&format!("{next:>6}\t{cut}{more}\n"));
        next += 1;
    }
    if next <= all {
        out.push_str(&format!(
            "(there are {all} lines; read on with offset {next})\n"
        ));
    }
    out
}

/// `text` with `old` replaced, in the line endings of the file.
fn replaced(text: &str, old: &str, new: &str, all: bool) -> Result<String, String> {
    if old.is_empty() {
        return Err("`old_string` is empty. To write a whole file use Write.".into());
    }
    if old == new {
        return Err("`old_string` and `new_string` are the same.".into());
    }
    let crlf = |s: &str| s.replace("\r\n", "\n").replace('\n', "\r\n");
    let (old, new) = if text.contains("\r\n") && !text.contains(old) {
        (crlf(old), crlf(new))
    } else {
        (old.to_owned(), new.to_owned())
    };
    match text.matches(&old).count() {
        0 => Err("`old_string` is not in the file. Read it again and copy the text exactly.".into()),
        1 => Ok(text.replacen(&old, &new, 1)),
        _ if all => Ok(text.replace(&old, &new)),
        n => Err(format!(
            "`old_string` is in the file {n} times. Give more of the text around it, or set `replace_all`."
        )),
    }
}

impl Host {
    async fn answer(&self, call: ServerCall) -> Answer {
        // Background commands have a limit of their own, and waiting for one takes no session.
        let _turn = match &call {
            ServerCall::Output { .. } | ServerCall::Kill { .. } => None,
            _ => self.turns.acquire().await.ok(),
        };
        match call {
            ServerCall::Run {
                command,
                limit,
                background: false,
            } => self.run(command, limit).await,
            ServerCall::Run { command, .. } => self.start(command),
            ServerCall::Output { id, wait } => self.output(&id, wait).await,
            ServerCall::Kill { id } => match lock(&self.shells).1.remove(&id) {
                Some(_) => Ok(ServerAnswer::text("Ended.")),
                None => Err(no("There is no command with this id any more.")),
            },
            ServerCall::Read { path, from, lines } => self.read(&path, from, lines).await,
            ServerCall::Write { path, content } => self.write(&path, content).await,
            ServerCall::Edit {
                path,
                old,
                new,
                all,
            } => self.edit(&path, &old, &new, all).await,
            ServerCall::Search(search) => self.search(search).await,
            ServerCall::Find { pattern, path } => self.find(&pattern, &path).await,
        }
    }

    /// The whole path on the server.
    fn place(&self, path: &str) -> Result<String, String> {
        if path.starts_with('~') {
            return Err(no("Write the path in full, without `~`."));
        }
        if path.starts_with('/') {
            return Ok(path.to_owned());
        }
        let folder = self.folder.trim_end_matches('/');
        Ok(match path.trim_start_matches("./") {
            "" | "." => self.folder.clone(),
            p => format!("{folder}/{p}"),
        })
    }

    fn job(&self, command: String, limit: Duration) -> Job {
        Job {
            command,
            folder: self.folder.clone(),
            path: self.path.clone(),
            limit,
        }
    }

    async fn run(&self, command: String, limit: Duration) -> Answer {
        let out = Mutex::new(Output::new(OUTPUT));
        let end = self.session.exec(&self.job(command, limit), &out).await;
        let text = lock(&out).take();
        match end {
            Ok(end) => Ok(ServerAnswer {
                is_error: end != End::Exit(0),
                ..ServerAnswer::text(with_note(text, how_it_ended(end, limit)))
            }),
            Err(e) => {
                let mut answer = failed(e);
                if !text.is_empty() {
                    answer.push_str(&format!(
                        " The command had begun. The server ends it within half a minute. Its output so far:\n{text}"
                    ));
                }
                Err(answer)
            }
        }
    }

    fn start(&self, command: String) -> Answer {
        let mut shells = lock(&self.shells);
        let running = shells.1.values().filter(|s| s.end.borrow().is_none());
        if running.count() >= IN_BACKGROUND {
            return Err(no(format!(
                "At most {IN_BACKGROUND} commands can run in the background. End one with KillShell first."
            )));
        }
        // It ends with the run at the latest.
        let job = self.job(command, Duration::from_secs(24 * 3600));
        let out = Arc::new(Mutex::new(Output::new(OUTPUT)));
        let (tell, end) = watch::channel(None);
        let (session, kept) = (self.session.clone(), out.clone());
        let task = tokio::spawn(async move {
            let end = match session.exec(&job, &kept).await {
                Ok(end) => how_it_ended(end, job.limit).unwrap_or("[exit code 0]".into()),
                Err(e) => failed(e),
            };
            let _ = tell.send(Some(end));
        });
        shells.0 += 1;
        let id = format!("shell-{}", shells.0);
        let task = task.abort_handle();
        shells.1.insert(id.clone(), Shell { out, end, task });
        Ok(ServerAnswer::text(format!(
            "It runs in the background as {id}. See its output with BashOutput."
        )))
    }

    async fn output(&self, id: &str, wait: Duration) -> Answer {
        let found = {
            let shells = lock(&self.shells);
            shells.1.get(id).map(|s| (s.out.clone(), s.end.clone()))
        };
        let Some((out, mut end)) = found else {
            return Err(no("There is no command with this id any more."));
        };
        let _ = tokio::time::timeout(wait, end.wait_for(Option::is_some)).await;
        let end = end.borrow().clone();
        let text = lock(&out).take();
        let note = end.unwrap_or_else(|| "[still running]".into());
        Ok(ServerAnswer::text(with_note(text, Some(note))))
    }

    async fn load(&self, place: &str) -> Result<(String, encoding::Encoding, FileStamp), String> {
        let (bytes, stamp) = self
            .session
            .read_file(place, MAX_FILE)
            .await
            .map_err(failed)?;
        let (text, kind) = encoding::decode(&bytes).map_err(no)?;
        Ok((text, kind, stamp))
    }

    fn saw(&self, place: String, stamp: FileStamp) {
        lock(&self.seen).insert(place, stamp);
    }

    async fn read(&self, path: &str, from: usize, lines: usize) -> Answer {
        if let Some(file) = self.pane_file(path)? {
            let text = tokio::fs::read_to_string(file).await;
            let text = text.map_err(|e| no(e.to_string()))?;
            return Ok(ServerAnswer::text(numbered(&text, from, lines)));
        }
        let place = self.place(path)?;
        if let Some(kind) = agents::images::media_type(Path::new(&place)) {
            let most = agents::images::MAX_IMAGE_BYTES;
            let (bytes, _) = self.session.read_file(&place, most).await.map_err(failed)?;
            let data = base64::engine::general_purpose::STANDARD.encode(bytes);
            return Ok(ServerAnswer {
                image: Some((kind.into(), data)),
                ..ServerAnswer::default()
            });
        }
        let (text, _, stamp) = self.load(&place).await?;
        self.saw(place, stamp);
        Ok(ServerAnswer::text(numbered(&text, from, lines)))
    }

    async fn edit(&self, path: &str, old: &str, new: &str, all: bool) -> Answer {
        if let Some(file) = self.pane_file(path)? {
            let text = tokio::fs::read_to_string(&file).await;
            let text = text.map_err(|e| no(e.to_string()))?;
            let now = replaced(&text, old, new, all).map_err(no)?;
            let done = tokio::fs::write(&file, now).await;
            return match done {
                Ok(()) => Ok(ServerAnswer::text(format!("Changed {path}."))),
                Err(e) => Err(no(e.to_string())),
            };
        }
        let place = self.place(path)?;
        let (text, kind, stamp) = self.load(&place).await?;
        let now = replaced(&text, old, new, all).map_err(no)?;
        let bytes = encoding::encode(&now, kind)
            .map_err(|c| no(format!("The file's encoding has no “{c}”.")))?;
        let stamp = self
            .session
            .write_file(&place, &bytes, Some(&stamp))
            .await
            .map_err(failed)?;
        self.saw(place.clone(), stamp);
        Ok(ServerAnswer {
            change: Some(change(&place, Some(&text), &now)),
            ..ServerAnswer::text(format!("Changed {place}."))
        })
    }

    async fn write(&self, path: &str, content: String) -> Answer {
        if let Some(file) = self.pane_file(path)? {
            return match tokio::fs::write(&file, content).await {
                Ok(()) => Ok(ServerAnswer::text(format!("Wrote {path}."))),
                Err(e) => Err(no(e.to_string())),
            };
        }
        let place = self.place(path)?;
        if content.len() as u64 > MAX_FILE {
            return Err(no("This is too much for one file."));
        }
        match self.load(&place).await {
            Ok((text, _, stamp)) => {
                let known = lock(&self.seen).get(&place).cloned();
                if known.as_ref() != Some(&stamp) {
                    return Err(no(match known {
                        Some(_) => "The file changed since you read it, so nothing was written. Read it again.",
                        None => "There is such a file already, so nothing was written. Read it first.",
                    }));
                }
                let stamp = self
                    .session
                    .write_file(&place, content.as_bytes(), Some(&stamp))
                    .await
                    .map_err(failed)?;
                self.saw(place.clone(), stamp);
                Ok(ServerAnswer {
                    change: Some(change(&place, Some(&text), &content)),
                    ..ServerAnswer::text(format!("Wrote {place}."))
                })
            }
            // Never over something that could not be read: only where nothing is.
            Err(_) => {
                if let Some((above, _)) = place.rsplit_once('/').filter(|(a, _)| !a.is_empty()) {
                    self.session.create_dirs(above).await.map_err(failed)?;
                }
                let done = self
                    .session
                    .write_new_file(&place, content.as_bytes())
                    .await;
                let stamp = done.map_err(|e| match e {
                    RemoteError::Exists => {
                        no("There is a file of that name that cannot be read as text, so nothing was written.")
                    }
                    e => failed(e),
                })?;
                self.saw(place.clone(), stamp);
                Ok(ServerAnswer {
                    change: Some(change(&place, None, &content)),
                    ..ServerAnswer::text(format!("Wrote the new file {place}."))
                })
            }
        }
    }

    /// Runs one of our own commands to its end.
    async fn look(&self, command: String, keep: usize) -> Result<String, String> {
        let out = Mutex::new(Output::new(keep));
        let job = self.job(command, SEARCHING);
        match self.session.exec(&job, &out).await.map_err(failed)? {
            End::Exit(_) => Ok(lock(&out).take()),
            _ => Err(no("The search took too long. Search a smaller folder.")),
        }
    }

    async fn search(&self, s: Search) -> Answer {
        let place = match s.path.as_str() {
            "" | "." | "./" => ".".to_owned(),
            p => self.place(p)?,
        };
        let mut c = "grep -rIEs".to_owned();
        if s.ignore_case {
            c.push('i');
        }
        c.push(if s.lines { 'n' } else { 'l' });
        for skip in SKIP {
            c.push_str(&format!(" --exclude-dir={skip}"));
        }
        if let Some(names) = &s.names {
            c.push_str(&format!(" --include={}", quoted(names)));
        }
        if s.lines && s.around > 0 {
            c.push_str(&format!(" -C {}", s.around));
        }
        let c = format!(
            "{c} -e {} -- {} | head -n {}",
            quoted(&s.pattern),
            quoted(&place),
            s.most + 1
        );
        let text = self.look(c, READ).await?;
        let mut lines: Vec<String> = text
            .lines()
            .map(|l| {
                let l = l.strip_prefix("./").unwrap_or(l);
                l.chars().take(LINE / 4).collect()
            })
            .collect();
        if lines.is_empty() {
            return Ok(ServerAnswer::text("Nothing found."));
        }
        if lines.len() as u64 > s.most {
            lines.truncate(s.most as usize);
            lines.push("(there is more)".into());
        }
        Ok(ServerAnswer::text(lines.join("\n")))
    }

    async fn find(&self, pattern: &str, path: &str) -> Answer {
        let pattern = pattern.trim_start_matches("./");
        if pattern.starts_with(['/', '~']) || pattern.split('/').any(|p| p == "..") {
            return Err(no("Give the folder as `path`, and the pattern from there."));
        }
        // A name alone means: wherever it is.
        let deep = if pattern.contains('/') {
            pattern.to_owned()
        } else {
            format!("**/{pattern}")
        };
        let glob = globset::GlobBuilder::new(&deep)
            .literal_separator(true)
            .build()
            .map_err(|e| no(e.to_string()))?
            .compile_matcher();
        let place = self.place(path)?;
        let name = pattern.rsplit('/').next().unwrap_or_default();
        let name = if name.contains(['{', '}', '[', ']', '\\']) || name.contains("**") {
            String::new()
        } else {
            format!(" -name {}", quoted(name))
        };
        let skip: Vec<String> = SKIP.iter().map(|s| format!("-name {s}")).collect();
        let what = format!(". \\( {} \\) -prune -o -type f{name}", skip.join(" -o "));
        let text = self
            .look(
                format!(
                    "cd -- {} || exit; if find . -maxdepth 0 -printf '' 2>/dev/null; \
                     then find {what} -printf '%T@ %p\\0' 2>/dev/null; \
                     else find {what} -print0 2>/dev/null; fi",
                    quoted(&place)
                ),
                6 * 1024 * 1024,
            )
            .await?;
        let mut found: Vec<(f64, &str)> = text
            .split('\0')
            .filter_map(|l| {
                let (time, file) = match l.split_once(' ') {
                    Some((t, f)) if f.starts_with("./") => (t.parse().unwrap_or(0.), f),
                    _ => (0., l),
                };
                Some((time, file.strip_prefix("./")?))
            })
            .filter(|(_, f)| glob.is_match(f))
            .collect();
        if found.is_empty() {
            return Ok(ServerAnswer::text("Nothing found."));
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
        let base = place.trim_end_matches('/');
        let all = found.len();
        let mut lines: Vec<String> = found
            .into_iter()
            .take(MAX_FOUND)
            .map(|(_, f)| format!("{base}/{f}"))
            .collect();
        if all > MAX_FOUND {
            lines.push(format!("({} more)", all - MAX_FOUND));
        }
        Ok(ServerAnswer::text(lines.join("\n")))
    }

    /// The file on this computer a `pane:` path stands for. Only inside the folder of a program
    /// Claude may change.
    fn pane_file(&self, path: &str) -> Result<Option<PathBuf>, String> {
        let Some(rest) = path.strip_prefix(PANE_PATH) else {
            return Ok(None);
        };
        let (name, file) = rest.split_once('/').unwrap_or((rest, ""));
        let folder = lock(&self.panes).iter().find(|(n, _)| n == name).cloned();
        let folder = folder.ok_or_else(|| no("There is no such program for the pane."))?;
        let file = Path::new(file);
        let plain = file.components().all(|c| matches!(c, Component::Normal(_)));
        if !plain || file.as_os_str().is_empty() {
            return Err(no(format!("Use a path like {PANE_PATH}{name}/main.py.")));
        }
        let whole = folder.1.join(file);
        // Nothing in there may lead elsewhere.
        let inside = |p: &Path| {
            let real = p.canonicalize().ok()?;
            real.starts_with(folder.1.canonicalize().ok()?)
                .then_some(())
        };
        let above = whole.parent().and_then(inside);
        if above.is_none() || (whole.exists() && inside(&whole).is_none()) || whole.is_symlink() {
            return Err(no("That is not a file of the program."));
        }
        Ok(Some(whole))
    }
}

#[cfg(test)]
mod tests;
