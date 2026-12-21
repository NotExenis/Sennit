//! Files and folders the app is started with (`claude-ide src/main.rs:12`, "Open with" in a
//! file manager), and handing them to an app that is already running.
//!
//! The first app to start holds a file lock. A later start with only files leaves them as a
//! request file in `<data>/open-requests/`; the running app picks it up and the new process
//! ends. If nothing picks it up in time the new process opens the files itself. A folder
//! always gets its own window. No sockets, so it works the same on every system. UI-free.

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

/// What the app was started with.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Launch {
    pub folder: Option<PathBuf>,
    pub files: Vec<OpenFile>,
}

impl Launch {
    pub fn is_empty(&self) -> bool {
        self.folder.is_none() && self.files.is_empty()
    }

    /// Reads arguments: paths (relative ones from `cwd`), `file://` addresses, and
    /// `path:line` or `path:line:column`. Options (`-x`) are ignored until a `--`. With
    /// several folders the last one is used.
    pub fn parse(args: impl IntoIterator<Item = String>, cwd: &Path) -> Self {
        let mut out = Self::default();
        let mut options = true;
        for arg in args {
            if options && arg == "--" {
                options = false;
                continue;
            }
            if arg.is_empty() || (options && arg.starts_with('-')) {
                continue;
            }
            let (path, line) = split_line(&from_url(&arg).unwrap_or(arg), cwd);
            if path.is_dir() {
                out.folder = Some(path);
            } else {
                out.files.push(OpenFile { path, line });
            }
        }
        out
    }

    fn to_json(&self) -> String {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|f| json!({"path": f.path.to_string_lossy(), "line": f.line}))
            .collect();
        json!({ "files": files }).to_string()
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
        })
    }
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
        Self { requests, lock }
    }

    /// Gives the files to the running app. True when it took them, so this process can end.
    pub fn hand_over(&self, launch: &Launch) -> bool {
        if self.lock.is_some() || launch.folder.is_some() || launch.files.is_empty() {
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
        let d =
            std::env::temp_dir().join(format!("claude-ide-test-la-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn parse(args: &[&str], cwd: &Path) -> Launch {
        Launch::parse(args.iter().map(|s| s.to_string()), cwd)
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
        assert!(parse(&["-psn_0_1", "--flag", ""], &d).is_empty());
        assert_eq!(parse(&["--", "-x"], &d).files, [file("-x", None)]);
        #[cfg(unix)]
        {
            let url = format!("file://{}/a%20b.rs", d.display());
            assert_eq!(parse(&[&url], &d).files, [file("a b.rs", None)]);
        }
        let _ = std::fs::remove_dir_all(&d);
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
