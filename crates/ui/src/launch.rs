//! What the app is started with: files and folders (`sennit src/main.rs:12`, "Open with" in a
//! file manager), Claude's options and a first message (`sennit --model opus "fix the tests"`),
//! and handing files to an app that is already running.
//!
//! The first app to start holds a file lock. A later start with only files leaves them as a
//! request file in `<data>/open-requests/`; the running app picks it up and the new process
//! ends. If nothing picks it up in time the new process opens the files itself. A folder or a
//! chat always gets its own window. No sockets, so it works the same on every system. UI-free.

use agents::options::{self, ChatOptions, Resume};
use serde_json::{json, Value};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// How often a running app looks for requests, and how long a new one waits for it.
const POLL: Duration = Duration::from_millis(250);
const HANDOVER_WAIT: Duration = Duration::from_millis(1500);

/// A file to open, with the 0-based line to go to.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenFile {
    pub path: PathBuf,
    pub line: Option<usize>,
}

/// The chat to start with.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatStart {
    pub prompt: Option<String>,
    pub options: ChatOptions,
    /// Title for a new chat.
    pub name: Option<String>,
    pub account: Option<String>,
    pub resume: Option<Resume>,
}

/// What the app was started with.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Launch {
    pub folder: Option<PathBuf>,
    pub files: Vec<OpenFile>,
    pub chat: Option<ChatStart>,
    /// Talk to the assistant on screen, as its button does.
    pub talk: bool,
}

/// What a command line asks for.
#[derive(Debug, PartialEq)]
pub enum Command {
    Open(Box<Launch>),
    Help,
    Version,
}

pub const HELP: &str = "\
Sennit, a code editor with an AI chat

Usage: sennit [options] [file[:line] | folder]... [prompt]

  sennit                          open the current folder
  sennit src/main.rs:12           open a file at a line
  sennit \"fix the failing test\"   open the current folder and send a message
  sennit --talk                   talk to the assistant on screen, or stop it

Chat
  -c, --continue                  go on with the last chat in this folder
  -r, --resume [id or title]      open an earlier chat, or pick one
  -n, --name <name>               name the new chat
      --account <name>            use this account
      --model <model>             for example opus, sonnet, haiku
      --effort <level>            low, medium, high, xhigh, max

Claude's options (they stay with the chat)
      --system-prompt <text>, --system-prompt-file <file>
      --append-system-prompt <text>, --append-system-prompt-file <file>
      --permission-mode <mode>    acceptEdits, auto, dontAsk, manual, plan
      --add-dir <folders...>
      --allowedTools, --disallowedTools, --tools <tools...>
      --mcp-config <files...>, --strict-mcp-config
      --settings <file or json>, --setting-sources <list>
      --agent <name>, --agents <file or json>
      --plugin-dir <folder>, --plugin-url <url>
      --fallback-model <model>, --autocompact <size>, --betas <names...>
      --restricted, --safe-mode, --disable-slash-commands, --[no-]chrome

  -h, --help                      show this
  -v, --version                   show the version
";

impl Launch {
    pub fn is_empty(&self) -> bool {
        self.folder.is_none() && self.files.is_empty() && self.chat.is_none() && !self.talk
    }

    /// Reads paths (relative ones from `cwd`), `file://` addresses, and `path:line` or
    /// `path:line:column`. With several folders the last one is used.
    pub fn from_paths(paths: impl IntoIterator<Item = String>, cwd: &Path) -> Self {
        let mut out = Self::default();
        for p in paths.into_iter().filter(|p| !p.is_empty()) {
            let (path, line) = split_line(&from_url(&p).unwrap_or(p), cwd);
            if path.is_dir() {
                out.folder = Some(path);
            } else {
                out.files.push(OpenFile { path, line });
            }
        }
        out
    }

    /// Fills in the folder a terminal was in, where `claude` would run too. Without anything
    /// for the chat, the home folder and `/` do not count: that is only where a terminal
    /// starts, so the last folder is opened as usual.
    pub fn in_folder(mut self, cwd: &Path, terminal: bool, home: Option<&Path>) -> Self {
        let a_project = cwd.parent().is_some() && home != Some(cwd);
        let bare = self.files.is_empty() && !self.talk && terminal && a_project;
        if self.folder.is_none() && (self.chat.is_some() || bare) {
            self.folder = Some(cwd.to_path_buf());
        }
        self
    }

    fn to_json(&self) -> String {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|f| json!({"path": f.path.to_string_lossy(), "line": f.line}))
            .collect();
        json!({ "files": files, "talk": self.talk }).to_string()
    }

    fn from_json(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        let files = v["files"]
            .as_array()?
            .iter()
            .filter_map(|f| {
                Some(OpenFile {
                    path: f["path"].as_str()?.into(),
                    line: f["line"].as_u64().map(|n| n as usize),
                })
            })
            .collect();
        Some(Self {
            folder: None,
            files,
            chat: None,
            talk: v["talk"].as_bool().unwrap_or(false),
        })
    }
}

/// Reads a command line. The error is one sentence for the user.
pub fn parse_command_line(
    args: impl IntoIterator<Item = String>,
    cwd: &Path,
) -> Result<Command, String> {
    // Older versions of macOS add `-psn_…` when the app is started from Finder.
    let args: Vec<_> = args
        .into_iter()
        .filter(|a| !a.starts_with("-psn_"))
        .collect();
    if args == ["--talk"] {
        return Ok(Command::Open(Box::new(Launch {
            talk: true,
            ..Launch::default()
        })));
    }
    let parsed = options::parse(args, cwd)?;
    if parsed.help {
        return Ok(Command::Help);
    }
    if parsed.version {
        return Ok(Command::Version);
    }
    if let [word] = parsed.words.as_slice() {
        if options::is_subcommand(word) && !cwd.join(word).exists() {
            return Err(format!(
                "\u{201c}{word}\u{201d} is a command of `claude`; in Sennit this is under Settings \
                 (to send it as a message, add another word)"
            ));
        }
    }
    let (paths, prompt): (Vec<_>, Vec<_>) = parsed
        .words
        .into_iter()
        .filter(|w| !w.is_empty())
        .partition(|w| looks_like_path(w, cwd));
    let chat = ChatStart {
        prompt: (!prompt.is_empty()).then(|| prompt.join(" ")),
        options: parsed.options,
        name: parsed.name,
        account: parsed.account,
        resume: parsed.resume,
    };
    let mut launch = Launch::from_paths(paths, cwd);
    launch.chat = (chat != ChatStart::default()).then_some(chat);
    Ok(Command::Open(Box::new(launch)))
}

/// Tells a file or folder from a message: it exists, or it is written like one (`src/new.rs`).
fn looks_like_path(word: &str, cwd: &Path) -> bool {
    if word.starts_with("file://") || split_line(word, cwd).0.exists() {
        return true;
    }
    if word.contains(char::is_whitespace) || word.contains("://") {
        return false;
    }
    let extension = word.rsplit_once('.').is_some_and(|(_, e)| {
        e.chars().next().is_some_and(char::is_alphanumeric)
            && e.chars().all(|c| c.is_alphanumeric() || c == ':')
    });
    // A single word such as `/review` is a command for the agent, not a missing file.
    let nested = word.trim_start_matches('/').contains(['/', '\\']);
    extension || nested
}

/// `name:12` and `name:12:5` mean a line, unless a file of exactly that name exists.
fn split_line(arg: &str, cwd: &Path) -> (PathBuf, Option<usize>) {
    let full = |p: &str| {
        // `absolute` also tidies `./a`; it does not need the file to exist.
        let joined = cwd.join(p);
        std::path::absolute(&joined).unwrap_or(joined)
    };
    let whole = full(arg);
    if whole.exists() {
        return (whole, None);
    }
    let number = |s: &str| s.parse::<usize>().ok();
    if let Some((rest, last)) = arg.rsplit_once(':') {
        if let Some(n) = number(last).filter(|_| !rest.is_empty()) {
            let (name, line) = match rest.rsplit_once(':') {
                Some((name, l)) if !name.is_empty() && number(l).is_some() => {
                    (name, number(l).unwrap_or(n))
                }
                _ => (rest, n),
            };
            return (full(name), Some(line.saturating_sub(1)));
        }
    }
    (whole, None)
}

/// The path in a `file://` address (macOS and some file managers send those).
fn from_url(s: &str) -> Option<String> {
    let rest = s.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    let path = String::from_utf8(out).ok()?;
    // `file:///C:/x` on Windows.
    Some(match path.strip_prefix('/') {
        Some(p) if cfg!(windows) => p.to_string(),
        _ => path,
    })
}

/// This process's place among the running apps.
pub struct Instance {
    requests: PathBuf,
    /// Held by the app that answers requests.
    lock: Option<File>,
}

impl Instance {
    /// Takes the lock if no other app has it.
    pub fn join(root: &Path) -> Self {
        let requests = root.join("open-requests");
        let lock = std::fs::create_dir_all(&requests)
            .and_then(|_| File::create(root.join("instance.lock")))
            .ok()
            .filter(|f| f.try_lock().is_ok());
        FIRST.store(lock.is_some(), Ordering::Relaxed);
        Self { requests, lock }
    }

    /// Gives the files to the running app. True when it took them, so this process can end.
    pub fn hand_over(&self, launch: &Launch) -> bool {
        if self.lock.is_some()
            || launch.folder.is_some()
            || launch.chat.is_some()
            || (launch.files.is_empty() && !launch.talk)
        {
            return false;
        }
        let name = format!("{}.json", std::process::id());
        let (tmp, file) = (
            self.requests.join(format!("{name}.tmp")),
            self.requests.join(name),
        );
        let sent =
            std::fs::write(&tmp, launch.to_json()).and_then(|_| std::fs::rename(&tmp, &file));
        if sent.is_err() {
            return false;
        }
        let start = Instant::now();
        while start.elapsed() < HANDOVER_WAIT {
            if !file.exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        // Whoever removes the file has the request: if this fails, the app just took it.
        std::fs::remove_file(&file).is_err()
    }

    /// Starts answering requests on a thread of its own, if this app holds the lock.
    pub fn answer(self) {
        let Some(lock) = self.lock else { return };
        let requests = self.requests;
        std::thread::spawn(move || {
            let _held = lock;
            // Requests nobody waits for any more.
            take_requests(&requests);
            loop {
                std::thread::sleep(POLL);
                if ACCEPTING.load(Ordering::Relaxed) {
                    for launch in take_requests(&requests) {
                        send(launch);
                    }
                }
            }
        });
    }
}

/// Reads and removes the waiting requests.
fn take_requests(dir: &Path) -> Vec<Launch> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let text = std::fs::read_to_string(&path);
        // Only the one that removes it may act on it (see `hand_over`).
        if std::fs::remove_file(&path).is_ok() {
            out.extend(text.ok().and_then(|t| Launch::from_json(&t)));
        }
    }
    out
}

/// Whether this is the first of the running apps, which has the assistant on screen.
static FIRST: AtomicBool = AtomicBool::new(false);

pub fn is_first() -> bool {
    FIRST.load(Ordering::Relaxed)
}

/// Whether this app can open local files now (not while it shows a folder on a server).
static ACCEPTING: AtomicBool = AtomicBool::new(false);

pub fn set_accepting(yes: bool) {
    ACCEPTING.store(yes, Ordering::Relaxed);
}

type Channel = (
    mpsc::UnboundedSender<Launch>,
    std::sync::Mutex<Option<mpsc::UnboundedReceiver<Launch>>>,
);

fn channel() -> &'static Channel {
    static C: OnceLock<Channel> = OnceLock::new();
    C.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded_channel();
        (tx, std::sync::Mutex::new(Some(rx)))
    })
}

/// Passes something to open to the window (from any thread, also before it exists).
pub fn send(launch: Launch) {
    if !launch.is_empty() {
        let _ = channel().0.send(launch);
    }
}

/// The receiving end, for the window. Only the first caller gets it.
pub fn receiver() -> Option<mpsc::UnboundedReceiver<Launch>> {
    channel().1.lock().ok()?.take()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sennit-test-la-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn parse(args: &[&str], cwd: &Path) -> Launch {
        match parse_command_line(args.iter().map(|s| s.to_string()), cwd) {
            Ok(Command::Open(l)) => *l,
            other => panic!("{other:?}"),
        }
    }

    #[core::prelude::v1::test]
    fn reads_files_folders_and_lines() {
        let d = tempdir("args");
        std::fs::create_dir(d.join("proj")).unwrap();
        std::fs::write(d.join("a b.rs"), "").unwrap();
        std::fs::write(d.join("odd:7"), "").unwrap();
        let file = |p: &str, line| OpenFile {
            path: d.join(p),
            line,
        };
        let l = parse(
            &["proj", "a b.rs:12", "a b.rs:3:9", "odd:7", "./new.txt"],
            &d,
        );
        assert_eq!(l.folder, Some(d.join("proj")));
        assert_eq!(
            l.files,
            [
                file("a b.rs", Some(11)),
                file("a b.rs", Some(2)),
                file("odd:7", None),
                file("new.txt", None),
            ]
        );
        assert!(parse(&["-psn_0_1", ""], &d).is_empty());
        assert_eq!(parse(&["--", "-x.txt"], &d).files, [file("-x.txt", None)]);
        #[cfg(unix)]
        {
            let url = format!("file://{}/a%20b.rs", d.display());
            assert_eq!(parse(&[&url], &d).files, [file("a b.rs", None)]);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[core::prelude::v1::test]
    fn tells_a_message_from_a_path() {
        let d = tempdir("prompt");
        std::fs::create_dir(d.join("proj")).unwrap();
        let prompt = |args: &[&str]| parse(args, &d).chat.and_then(|c| c.prompt);
        assert_eq!(
            prompt(&["fix src/a.rs please"]).as_deref(),
            Some("fix src/a.rs please")
        );
        assert_eq!(prompt(&["hello"]).as_deref(), Some("hello"));
        assert_eq!(
            prompt(&["fix", "the", "bug"]).as_deref(),
            Some("fix the bug")
        );
        assert_eq!(prompt(&["why?"]).as_deref(), Some("why?"));
        assert_eq!(prompt(&["/review"]).as_deref(), Some("/review"));
        assert_eq!(
            prompt(&["https://example.com/a.html"]).as_deref(),
            Some("https://example.com/a.html")
        );
        for path in ["proj", "src/new.rs", "new.rs:12", "./proj"] {
            assert_eq!(prompt(&[path]), None, "{path}");
        }
        let l = parse(&["proj", "--model", "opus", "explain this"], &d);
        assert_eq!(l.folder, Some(d.join("proj")));
        let chat = l.chat.unwrap();
        assert_eq!(chat.options.model.as_deref(), Some("opus"));
        assert_eq!(chat.prompt.as_deref(), Some("explain this"));

        let line = |a: &[&str]| parse_command_line(a.iter().map(|s| s.to_string()), &d);
        assert_eq!(line(&["--help"]), Ok(Command::Help));
        assert_eq!(line(&["-v"]), Ok(Command::Version));
        assert!(line(&["mcp"]).is_err() && line(&["--nope"]).is_err());
        let talk = parse(&["--talk"], &d);
        assert!(talk.talk && !talk.is_empty());
        assert_eq!(Launch::from_json(&talk.to_json()), Some(talk));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[core::prelude::v1::test]
    fn a_terminal_starts_in_its_folder() {
        let (home, work) = (Path::new("/home/x"), Path::new("/home/x/work"));
        let folder = |l: Launch, cwd, terminal| l.in_folder(cwd, terminal, Some(home)).folder;
        let chat = || Launch {
            chat: Some(ChatStart::default()),
            ..Launch::default()
        };
        assert_eq!(folder(Launch::default(), work, true), Some(work.into()));
        assert_eq!(folder(Launch::default(), work, false), None);
        assert_eq!(folder(Launch::default(), home, true), None);
        assert_eq!(folder(Launch::default(), Path::new("/"), true), None);
        assert_eq!(folder(chat(), home, true), Some(home.into()));
        let file = Launch {
            files: vec![OpenFile {
                path: "/a.rs".into(),
                line: None,
            }],
            ..Launch::default()
        };
        assert_eq!(folder(file, work, true), None, "goes to the running app");
    }

    #[core::prelude::v1::test]
    fn a_running_app_takes_the_files() {
        let d = tempdir("hand");
        let running = Instance::join(&d);
        assert!(running.lock.is_some());
        let files = Launch {
            folder: None,
            files: vec![OpenFile {
                path: "/x/ü.rs".into(),
                line: Some(4),
            }],
            chat: None,
            talk: false,
        };
        assert!(!running.hand_over(&files), "it opens its own files itself");

        let late = Instance::join(&d);
        assert!(late.lock.is_none());
        let requests = running.requests.clone();
        let app = std::thread::spawn(move || loop {
            let got = take_requests(&requests);
            if !got.is_empty() {
                return got;
            }
            std::thread::sleep(Duration::from_millis(10));
        });
        assert!(late.hand_over(&files));
        assert_eq!(app.join().unwrap(), std::slice::from_ref(&files));

        // An app that does not answer: the new one opens the files, and no request is left.
        assert!(!late.hand_over(&files));
        assert!(take_requests(&late.requests).is_empty());
        // A folder gets its own window.
        let folder = Launch {
            folder: Some("/x".into()),
            ..files.clone()
        };
        assert!(!late.hand_over(&folder));
        // Once the first app is gone the next one takes its place.
        drop(running);
        assert!(Instance::join(&d).lock.is_some());
        let _ = std::fs::remove_dir_all(&d);
    }
}
