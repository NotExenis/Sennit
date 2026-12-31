//! Commands of the AI on a server: with a time limit, output that is read while they run, and an end
//! that also reaches what they started, when the caller gives up or the connection is gone.
//!
//! The server watches over each command itself. We send it a sign of life every few seconds; once
//! that stops coming, or our end of the connection closes, it ends the command. It answers each
//! sign, so a server that hangs is noticed here too, whatever the connection's own settings are.
use crate::files::{sq, sqp, Result};
use crate::{base_args, classify, Check, RemoteError, Session};
use base64::Engine;
use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::time::Instant;

/// How often we say that we are still there.
const BEAT: Duration = Duration::from_secs(5);
/// How long the server goes on without hearing from us, in seconds.
const LEASE: u32 = 30;
/// How long we wait without hearing from the server.
const SILENCE: Duration = Duration::from_secs(20);
/// A command that writes more than this is ended.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// One command to run.
#[derive(Debug, Clone)]
pub struct Job {
    pub command: String,
    /// The folder it starts in.
    pub folder: String,
    /// `PATH` as a terminal has it (`Facts::path`); empty: what the server gives by itself.
    pub path: String,
    pub limit: Duration,
}

/// How a command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Exit(i32),
    TimedOut,
    /// It wrote far more than anyone reads.
    TooMuch,
}

/// The output of a command: its start and its end, when it is long.
#[derive(Debug)]
pub struct Output {
    keep: usize,
    head: Vec<u8>,
    tail: VecDeque<u8>,
    left_out: u64,
}

impl Output {
    /// Keeps about `keep` bytes, most of them from the end.
    pub fn new(keep: usize) -> Self {
        Self {
            keep,
            head: Vec::new(),
            tail: VecDeque::new(),
            left_out: 0,
        }
    }

    fn push(&mut self, mut data: &[u8]) {
        let room = (self.keep / 3).saturating_sub(self.head.len());
        if room > 0 {
            let (start, rest) = data.split_at(room.min(data.len()));
            self.head.extend_from_slice(start);
            data = rest;
        }
        self.tail.extend(data);
        let over = self.tail.len().saturating_sub(self.keep - self.keep / 3);
        self.tail.drain(..over);
        self.left_out += over as u64;
    }

    /// What came since the last call.
    pub fn take(&mut self) -> String {
        let now = std::mem::replace(self, Self::new(self.keep));
        let tail: Vec<u8> = now.tail.into();
        if now.left_out == 0 {
            return String::from_utf8_lossy(&[now.head, tail].concat()).into_owned();
        }
        format!(
            "{}\n\n… {} bytes left out …\n\n{}",
            String::from_utf8_lossy(&now.head),
            now.left_out,
            String::from_utf8_lossy(&tail)
        )
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Finds `needle` in `data`.
fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len()).position(|w| w == needle)
}

/// A word that no output has by chance.
pub(crate) fn mark() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    format!("sennit-{:x}-{time:x}-{n:x}", std::process::id())
}

/// What runs on the server. Read as a whole before any of it runs (the braces), because our signs of
/// life come in through the same stdin.
fn script(job: &Job, mark: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(&job.command);
    let path = if job.path.is_empty() {
        String::new()
    } else {
        format!("PATH={}; export PATH\n", sq(&job.path))
    };
    format!(
        r#"{{
printf '%s\n' {mark}
cd -- {folder} || {{ printf '\n%s:-1\n' {mark}; exit; }}
{path}cmd=$(printf %s '{b64}' | {{ base64 -d 2>/dev/null || base64 -D; }}; printf x)
cmd=${{cmd%x}}
if command -v bash >/dev/null 2>&1; then set -- bash --norc -c "$cmd"; else set -- sh -c "$cmd"; fi
SENNIT_RUN={mark}; export SENNIT_RUN
exec 3<&0 4>&2
if command -v setsid >/dev/null 2>&1; then
  SHLVL=2 setsid "$@" </dev/null 2>&1 3<&- 4>&- & pid=$!
else
  set -m; "$@" </dev/null 2>&1 3<&- 4>&- & pid=$!; set +m
fi
# Also what moved to a session of its own, by the variable it inherited.
ours() {{
  for e in /proc/[0-9]*/environ; do
    tr '\0' '\n' 2>/dev/null <"$e" | grep -qx 'SENNIT_RUN={mark}' || continue
    p=${{e#/proc/}}; echo "${{p%/environ}}"
  done
}}
(
  unset SENNIT_RUN
  (read -t 1 -r _) </dev/null >/dev/null 2>&1; [ $? -gt 1 ] && t= || t="-t {LEASE}"
  while read $t -r _ <&3; do echo . >&4; done
  trap '' TERM HUP PIPE
  kill -TERM -"$pid" 2>/dev/null; sleep 1
  kill -KILL -"$pid" $(ours) 2>/dev/null
) >/dev/null 2>&1 & watch=$!
exec 3<&-
wait "$pid"; rc=$?
# Before we say that it is over: then our side hangs up, which must not end what is to stay.
kill "$watch" 2>/dev/null; wait "$watch" 2>/dev/null
printf '\n%s:%s\n' {mark} "$rc"
exit
}}
"#,
        folder = sqp(&job.folder),
    )
}

/// What the server's stdout says, taken apart as it comes.
struct Reader {
    start: Vec<u8>,
    end: Vec<u8>,
    begun: bool,
    /// Not passed on yet: it may be the beginning of the end.
    held: Vec<u8>,
}

impl Reader {
    fn new(mark: &str) -> Self {
        Self {
            start: format!("{mark}\n").into_bytes(),
            end: format!("\n{mark}:").into_bytes(),
            begun: false,
            held: Vec::new(),
        }
    }

    /// Passes on what is output of the command. The exit code once it ended.
    fn feed(&mut self, data: &[u8], out: &Mutex<Output>) -> Option<i32> {
        self.held.extend_from_slice(data);
        if !self.begun {
            // Before it is what the login shell prints when it starts.
            let at = find(&self.held, &self.start)?;
            self.held.drain(..at + self.start.len());
            self.begun = true;
        }
        if let Some(at) = find(&self.held, &self.end) {
            let rest = &self.held[at + self.end.len()..];
            let line = rest.iter().position(|b| *b == b'\n')?;
            let code = std::str::from_utf8(&rest[..line]).ok()?.parse().ok();
            lock(out).push(&self.held[..at]);
            return Some(code.unwrap_or(1));
        }
        // Only what may be the beginning of the end waits: a server that says "ready" and goes on
        // running is heard at once.
        let most = self.held.len().min(self.end.len());
        let waits = (1..=most)
            .rev()
            .find(|n| self.held.ends_with(&self.end[..*n]));
        let safe = self.held.len() - waits.unwrap_or(0);
        lock(out).push(&self.held[..safe]);
        self.held.drain(..safe);
        None
    }

    /// It will not end any more.
    fn give_up(self, out: &Mutex<Output>) {
        if self.begun {
            lock(out).push(&self.held);
        }
    }
}

/// What a server is like, for the AI that works on it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub user: String,
    pub host: String,
    /// `Linux x86_64, Ubuntu 22.04.5 LTS`
    pub system: String,
    pub root: bool,
    /// `PATH` in a terminal of the user.
    pub path: String,
    /// The project's `CLAUDE.md` files, from the outermost folder in, with their paths.
    pub notes: Vec<(String, String)>,
}

/// Most bytes read of each `CLAUDE.md`.
const MAX_NOTES: usize = 60_000;

impl Session {
    /// The `ssh` that runs `sh` on the server, or bash where it is.
    fn shell(&self) -> Command {
        #[cfg(all(test, unix))]
        if self.is_local() {
            let mut c = Command::new("sh");
            c.arg("-s");
            return c;
        }
        let mut c = Command::new("ssh");
        c.args(["-o", "BatchMode=yes", "-o"])
            .arg(format!("ConnectTimeout={}", crate::connect_timeout_secs()))
            .args(self.extra_args())
            .args(base_args(self.target(), self.control_dir()))
            // One string in single quotes, which every login shell passes on as it is. Not every
            // `sh` can wait for input with a time limit.
            .arg("sh -c 'command -v bash >/dev/null 2>&1 && exec bash -s; exec sh -s'");
        c
    }

    /// Runs a command until it ends, and what it started with it if this is dropped or fails.
    /// Its output (both kinds, in order) goes to `out` as it comes.
    pub async fn exec(&self, job: &Job, out: &Mutex<Output>) -> Result<End> {
        let mark = mark();
        let mut cmd = self.shell();
        crate::quiet(&mut cmd);
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| RemoteError::Spawn(e.to_string()))?;
        let (Some(mut stdin), Some(mut stdout), Some(mut stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(RemoteError::Spawn("no pipes".into()));
        };
        // Beside the reading: a long command fills the pipe.
        let body = script(job, &mark);
        let signs = async move {
            let mut next = body.into_bytes();
            while stdin.write_all(&next).await.is_ok() && stdin.flush().await.is_ok() {
                tokio::time::sleep(BEAT).await;
                next = b"\n".to_vec();
            }
            // Not running does not mean read to the end: the readers decide.
            std::future::pending::<()>().await
        };
        let mut reader = Reader::new(&mark);
        let mut errors: Vec<u8> = Vec::new();
        let (mut a, mut b) = ([0u8; 16 * 1024], [0u8; 4096]);
        let mut total = 0u64;
        let mut stderr_open = true;
        let mut heard = Instant::now();
        let connecting = Duration::from_secs(u64::from(crate::connect_timeout_secs())) + SILENCE;
        let mut until: Option<Instant> = None;
        tokio::pin!(signs);
        let end = loop {
            let patience = if reader.begun { SILENCE } else { connecting };
            let far = heard + Duration::from_secs(24 * 3600);
            tokio::select! {
                n = stdout.read(&mut a) => {
                    let n = n.unwrap_or(0);
                    if n == 0 {
                        break None;
                    }
                    heard = Instant::now();
                    total += n as u64;
                    if let Some(code) = reader.feed(&a[..n], out) {
                        if code < 0 {
                            let why = "the folder is not there any more, or may not be opened";
                            return Err(RemoteError::Failed(why.into()));
                        }
                        return Ok(End::Exit(code));
                    }
                    if reader.begun && until.is_none() {
                        until = Some(Instant::now() + job.limit);
                    }
                    if total > MAX_BYTES {
                        break Some(End::TooMuch);
                    }
                }
                n = stderr.read(&mut b), if stderr_open => {
                    let n = n.unwrap_or(0);
                    stderr_open = n > 0;
                    heard = Instant::now();
                    if !reader.begun && errors.len() < 16 * 1024 {
                        errors.extend_from_slice(&b[..n]);
                    }
                }
                _ = &mut signs => {}
                _ = tokio::time::sleep_until(heard + patience) => break None,
                _ = tokio::time::sleep_until(until.unwrap_or(far)), if until.is_some() => {
                    break Some(End::TimedOut);
                }
            }
        };
        let begun = reader.begun;
        reader.give_up(out);
        if let Some(end) = end {
            return Ok(end);
        }
        if begun {
            return Err(RemoteError::NotConnected("the connection was lost".into()));
        }
        // It never began: what `ssh` says about it comes last.
        let _ = tokio::time::timeout(Duration::from_secs(1), stderr.read_to_end(&mut errors)).await;
        let text = String::from_utf8_lossy(&errors);
        Err(RemoteError::NotConnected(match classify(&text) {
            Check::NeedsTerminal(m) | Check::Unreachable(m) => m,
            Check::Ready => "ssh failed".into(),
        }))
    }

    /// Looks at the server and the project before the AI starts. Also proves that it can be reached.
    pub async fn facts(&self, folder: &str) -> Result<Facts> {
        // The shell is started as a terminal does it, because that is where most people set `PATH`.
        let script = format!(
            r#"cd -- {folder} 2>/dev/null || {{ echo 'the folder is not there any more, or may not be opened' >&2; exit 2; }}
f() {{ printf '%s\0' "$1"; }}
f "$(id -un)"; f "$(id -u)"; f "$(hostname 2>/dev/null || uname -n)"; f "$(uname -sm)"
f "$( (. /etc/os-release && printf %s "$PRETTY_NAME") 2>/dev/null)"
sh=${{SHELL:-/bin/sh}}
p() {{ sed -n 's/.*sennit-path<\(.*\)>sennit-path.*/\1/p' | tail -n 1; }}
q='echo "sennit-path<$PATH>sennit-path"'
r=
command -v timeout >/dev/null 2>&1 && r=$(timeout -k 1 8 "$sh" -ilc "$q" </dev/null 2>/dev/null | p)
[ -n "$r" ] || r=$("$sh" -lc "$q" </dev/null 2>/dev/null | p)
f "$r"
d=$(pwd -P)
while :; do
  for n in CLAUDE.local.md .claude/CLAUDE.md CLAUDE.md; do
    [ -f "${{d%/}}/$n" ] && [ -r "${{d%/}}/$n" ] && {{ f "${{d%/}}/$n"; head -c {MAX_NOTES} -- "${{d%/}}/$n"; printf '\0'; }}
  done
  [ "$d" = / ] && break
  d=$(dirname -- "$d")
done"#,
            folder = sqp(folder)
        );
        parse_facts(&self.run(&script).await?)
            .ok_or_else(|| RemoteError::Failed("the server gave an unexpected answer".into()))
    }
}

fn parse_facts(out: &[u8]) -> Option<Facts> {
    let mut fields = out
        .split(|b| *b == 0)
        .map(|f| String::from_utf8_lossy(f).into_owned());
    let mut next = || fields.next();
    let (user, uid, host, kernel, name, path) =
        (next()?, next()?, next()?, next()?, next()?, next()?);
    let mut notes = Vec::new();
    while let (Some(file), Some(text)) = (next(), next()) {
        notes.push((file, text));
    }
    notes.reverse();
    let system = if name.is_empty() {
        kernel
    } else {
        format!("{kernel}, {name}")
    };
    // Fish shows a list with spaces when it is no `PATH` for it; then the server's own is better.
    let path = if path.starts_with('/') && !path.contains(" /") {
        path
    } else {
        String::new()
    };
    Some(Facts {
        user,
        root: uid == "0",
        host,
        system,
        path,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_output_keeps_its_start_and_its_end() {
        let mut o = Output::new(30);
        o.push(b"short");
        assert_eq!(o.take(), "short");
        assert_eq!(o.take(), "", "each part is given once");
        for _ in 0..100 {
            o.push(b"0123456789");
        }
        o.push(b"the end");
        let text = o.take();
        assert!(text.starts_with("0123456789\n\n… 977 bytes left out …"));
        assert!(text.ends_with("the end"), "{text}");
    }

    #[test]
    fn the_end_is_found_however_the_output_is_cut_up() {
        let all = b"Welcome! m1\nfake\nm1\nline\n\nm1x\n\nm1:3\nlate";
        for size in 1..all.len() {
            let out = Mutex::new(Output::new(1000));
            let mut r = Reader::new("m1");
            let code = all.chunks(size).find_map(|c| r.feed(c, &out));
            // The mark is found once: the greeting here has it too, which real ones cannot.
            assert_eq!(code, Some(3), "{size}");
            let text = lock(&out).take();
            assert_eq!(text, "fake\nm1\nline\n\nm1x\n", "{size}");
        }
    }

    #[test]
    fn output_is_passed_on_as_soon_as_it_comes() {
        let out = Mutex::new(Output::new(1000));
        let mut r = Reader::new("m1");
        assert_eq!(r.feed(b"m1\nready\n", &out), None);
        assert_eq!(
            lock(&out).take(),
            "ready",
            "the line break may begin the end"
        );
        assert_eq!(r.feed(b"m2\n", &out), None);
        assert_eq!(lock(&out).take(), "\nm2");
    }

    #[test]
    fn facts_are_read_with_the_outermost_notes_first() {
        let out = b"deploy\x000\x00web\x00Linux x86_64\x00Ubuntu 22.04\x00/usr/bin:/bin\x00/srv/app/CLAUDE.md\x00inner\n\x00/srv/CLAUDE.md\x00outer\x00";
        let f = parse_facts(out).unwrap();
        assert!(f.root && f.system == "Linux x86_64, Ubuntu 22.04");
        assert_eq!(f.path, "/usr/bin:/bin");
        let texts: Vec<&str> = f.notes.iter().map(|n| n.1.as_str()).collect();
        assert_eq!(texts, ["outer", "inner\n"]);
        assert_eq!(parse_facts(b"only\0two"), None);
    }

    #[cfg(target_os = "linux")]
    mod here {
        use super::super::*;
        use std::sync::Arc;

        fn job(command: &str) -> Job {
            Job {
                command: command.into(),
                folder: "/".into(),
                path: String::new(),
                limit: Duration::from_secs(20),
            }
        }

        async fn run(job: Job) -> (Result<End>, String) {
            let out = Mutex::new(Output::new(1000));
            let end = Session::local().exec(&job, &out).await;
            let text = lock(&out).take();
            (end, text)
        }

        fn alive(what: &str) -> bool {
            let out = std::process::Command::new("ps")
                .args(["-eo", "args"])
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.lines().any(|l| l == what)
        }

        async fn gone(what: &str) -> bool {
            for _ in 0..60 {
                if !alive(what) {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            false
        }

        #[tokio::test]
        async fn gives_output_in_order_and_the_exit_code() {
            let (end, text) = run(job(
                "echo one; echo two >&2; printf 'it'\"'\"'s $x\\n'; exit 4",
            ))
            .await;
            assert_eq!(end, Ok(End::Exit(4)));
            assert_eq!(text, "one\ntwo\nit's $x\n");
            let (end, text) = run(Job {
                folder: "/no such".into(),
                ..job("echo ran")
            })
            .await;
            assert!(matches!(end, Err(RemoteError::Failed(_))) && text.is_empty());
        }

        #[tokio::test]
        async fn what_a_command_leaves_running_does_not_hold_it_up() {
            let began = Instant::now();
            let (end, _) = run(job(
                "nohup sleep 4.0711 >/dev/null 2>&1 & sleep 4.0712 & echo up",
            ))
            .await;
            assert_eq!(end, Ok(End::Exit(0)));
            assert!(began.elapsed() < Duration::from_secs(3));
            // Long enough for a watch that was still on to end it.
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert!(alive("sleep 4.0711"), "a service that was started stays");
        }

        #[tokio::test]
        async fn a_time_limit_ends_the_children_too() {
            let (end, text) = run(Job {
                limit: Duration::from_millis(500),
                ..job("echo begun; setsid sleep 71.0721 & sleep 71.0722")
            })
            .await;
            assert_eq!((end, text.as_str()), (Ok(End::TimedOut), "begun\n"));
            assert!(gone("sleep 71.0721").await && gone("sleep 71.0722").await);
        }

        #[tokio::test]
        async fn dropping_it_ends_the_command() {
            let out = Arc::new(Mutex::new(Output::new(100)));
            let o = out.clone();
            let task = tokio::spawn(async move {
                Session::local()
                    .exec(&job("setsid sleep 71.0731 & sleep 71.0732"), &o)
                    .await
            });
            while !(alive("sleep 71.0731") && alive("sleep 71.0732")) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            task.abort();
            assert!(gone("sleep 71.0731").await && gone("sleep 71.0732").await);
        }

        #[tokio::test]
        async fn finds_out_about_the_place() {
            let d = std::env::temp_dir().join(format!("sennit-facts-{}", std::process::id()));
            std::fs::create_dir_all(d.join("in ner/.claude")).unwrap();
            std::fs::write(d.join("CLAUDE.md"), "outer").unwrap();
            std::fs::write(d.join("in ner/.claude/CLAUDE.md"), "inner").unwrap();
            let f = Session::local()
                .facts(&d.join("in ner").to_string_lossy())
                .await
                .unwrap();
            assert!(!f.user.is_empty() && !f.host.is_empty() && f.system.starts_with("Linux"));
            let texts: Vec<&str> = f.notes.iter().map(|n| n.1.as_str()).collect();
            assert!(texts.ends_with(&["outer", "inner"]), "{texts:?}");
            assert!(Session::local().facts("/no such").await.is_err());
            std::fs::remove_dir_all(&d).unwrap();
        }
    }
}
