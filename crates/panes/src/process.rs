//! A running pane program: its processes and the messages from and to it.
//!
//! The app starts the guard ([`crate::guard`]), and that starts the program, which has the
//! guard's stdin, stdout and stderr. One task per program (`watch`) decides when it is over.
mod queue;

use crate::guard::{GUARD_ARG, REPORT};
use crate::io::{read, ReadError};
use crate::lock::Lock;
use crate::messages::{FromProgram, ToProgram};
use crate::tools::Tools;
use queue::Queue;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{sleep_until, Instant};

/// How long a program may take to finish after `bye`.
const FINISH: Duration = Duration::from_secs(2);
/// The same when it is dropped or the app quits, and how long quitting may take for all programs together.
const FINISH_NOW: Duration = Duration::from_millis(90);
const QUIT: Duration = Duration::from_millis(150);
/// How long to wait for the last output of a program that ended.
const LAST_OUTPUT: Duration = Duration::from_secs(2);
/// How long to wait for its last lines on stderr after it was ended.
const LAST_LOG: Duration = Duration::from_millis(200);
/// A longer line on stderr is cut into several.
const MAX_LOG_LINE: u64 = 8 * 1024;
/// The most lines of stderr that wait to be taken.
const MAX_LOG_LINES: usize = 1000;
/// What `agents` keeps from Claude: a program that runs it would bill or use another login.
const LOGIN_VARS: [&str; 3] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the program has no command")]
    NoCommand,
    /// It would be looked up in the open project, which must not start programs.
    #[error("{0} has to be a full path, or a name without a folder")]
    RelativePath(String),
    #[error("the folder {0} does not exist")]
    NoFolder(PathBuf),
    #[error("could not start {0}: {1}")]
    Start(String, std::io::Error),
}

/// What to start.
pub struct Start {
    /// The program and its arguments. The program is a full path or a name to look up in `PATH`.
    pub command: Vec<String>,
    /// The folder it works in.
    pub folder: PathBuf,
    /// Keeps it off the internet. `None` only for the tests of this crate.
    pub lock: Option<Lock>,
    /// Set for it on top of the environment of the app.
    pub env: Vec<(String, OsString)>,
    /// Its first message.
    pub hello: ToProgram,
    /// Where the agent asks for its tools.
    pub tools: Option<Arc<Tools>>,
}

/// What comes from the program.
#[derive(Debug)]
pub enum Event {
    Message(FromProgram, Vec<u8>),
    /// A message that was left out. `why` is for the program, `line` the start of the message for
    /// its log. `seq`: it was a frame, which has to be answered all the same.
    Unusable {
        why: String,
        line: String,
        seq: Option<u64>,
    },
    /// A line it wrote to stderr.
    Log(String),
    /// `true`: it has read nothing for 60 s although messages wait. `false`: it reads again.
    Stuck(bool),
    /// It could not be started, ended, or was stopped, for the reason given. The last event.
    Exited(String),
}

/// A started program. Dropping it says `bye` and ends the program a moment later: closing the
/// window drops it before the app quits.
pub struct Program {
    shared: Arc<Shared>,
    /// A message asks to wait for the program to finish; dropped without one, there is no time.
    stop: Option<oneshot::Sender<()>>,
}

struct Shared {
    queue: Queue,
    /// `bye` was sent: events that nobody takes are dropped, so the program can read it.
    stopping: watch::Sender<bool>,
}

impl Shared {
    fn bye(&self) {
        self.queue.bye();
        self.stopping.send_replace(true);
    }
}

impl Program {
    /// Whether the message was taken: not after the program ended, or when far too many wait.
    pub fn send(&self, message: &ToProgram) -> bool {
        self.shared.queue.push(message)
    }

    /// Says `bye`, and ends the program if it is still there after 2 s. Returns at once;
    /// `Event::Exited` tells when it is over.
    pub fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        self.shared.bye();
    }
}

/// Starts a program. Must be called inside a tokio runtime. When the receiver is not read, the
/// program has to wait. A program that cannot be started is told with `Event::Exited`.
pub fn start(start: Start) -> Result<(Program, mpsc::Receiver<Event>), Error> {
    // Not the AppImage file, which would put another process between the app and the guard.
    let guard = std::env::current_exe().map_err(|e| Error::Start("the guard".into(), e))?;
    start_with_guard(start, &guard)
}

/// `start` with another executable as the guard: one that calls [`crate::guard::run`] when its
/// first argument is [`GUARD_ARG`].
pub fn start_with_guard(
    start: Start,
    guard: &Path,
) -> Result<(Program, mpsc::Receiver<Event>), Error> {
    let (name, args) = start.command.split_first().ok_or(Error::NoCommand)?;
    let path = Path::new(name);
    if name.is_empty() {
        return Err(Error::NoCommand);
    }
    if !path.is_absolute() && path.components().count() > 1 {
        return Err(Error::RelativePath(name.clone()));
    }
    if !start.folder.is_dir() {
        return Err(Error::NoFolder(start.folder));
    }
    // Before the guard runs, as its caller may only wait so long for the program.
    if let Some(lock) = &start.lock {
        lock.open(Path::new(&agents::program(name)));
    }
    let mut cmd = Command::new(guard);
    let lock = start.lock.map(|lock| serde_json::to_string(&lock));
    let lock = lock
        .transpose()
        .map_err(|e| Error::Start(name.clone(), e.into()))?;
    cmd.arg(GUARD_ARG)
        .arg(std::process::id().to_string())
        .arg(lock.unwrap_or_default())
        .arg(agents::program(name))
        .args(args)
        .current_dir(&start.folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.envs(start.env);
    for var in LOGIN_VARS {
        cmd.env_remove(var);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    agents::quiet(&mut cmd);
    let failed = |e| Error::Start(name.clone(), e);
    let mut processes = Processes(cmd.spawn().map_err(failed)?);
    let child = &mut processes.0;
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(failed(std::io::Error::other("no pipes")));
    };

    let shared = Arc::new(Shared {
        queue: Queue::default(),
        stopping: watch::Sender::new(false),
    });
    shared.queue.push(&start.hello);
    let tools = start.tools.map(|tools| {
        let to = shared.clone();
        let number = tools.connect(Box::new(move |message| to.queue.push(message)));
        (tools, number)
    });
    // Small, as each may carry a picture.
    let (events, events_rx) = mpsc::channel(2);
    let (stop, stopped) = oneshot::channel();

    let (to, tell) = (shared.clone(), events.clone());
    let writing = tokio::spawn(async move {
        let stuck = |is| {
            let tell = tell.clone();
            async move {
                let _ = tell.send(Event::Stuck(is)).await;
            }
        };
        to.queue.write(stdin, stuck).await;
    });
    let out = Out {
        events: events.clone(),
        stopping: shared.stopping.subscribe(),
        tools: tools.clone(),
    };
    let reading = tokio::spawn(read_messages(stdout, out));
    let logging = tokio::spawn(read_log(stderr, events.clone()));
    let running = Running::new();
    let watched = shared.clone();
    tokio::spawn(async move {
        let (why, log) = watch(processes, &watched, stopped, reading, logging).await;
        writing.abort();
        if let Some((tools, number)) = tools {
            tools.disconnect(number);
        }
        // Takes nothing more.
        watched.bye();
        drop(running);
        for line in log {
            let _ = events.send(Event::Log(line)).await;
        }
        let _ = events.send(Event::Exited(why)).await;
    });
    let program = Program {
        shared,
        stop: Some(stop),
    };
    Ok((program, events_rx))
}

/// Waits until the program ended or has to, and ends what is left of it. Returns the reason,
/// and the lines of its log that were not passed on yet.
async fn watch(
    mut processes: Processes,
    shared: &Shared,
    mut stop: oneshot::Receiver<()>,
    mut reading: JoinHandle<End>,
    mut logging: JoinHandle<Log>,
) -> (String, VecDeque<String>) {
    let mut quit = QUITTING.subscribe();
    let (mut read, mut logged, mut stopped, mut quitting) = (false, false, false, false);
    let mut broken = None;
    let mut log = Log::default();
    let mut until: Option<Instant> = None;
    let within = |until: &mut Option<Instant>, time| {
        let new = Instant::now() + time;
        *until = Some(until.map_or(new, |old| old.min(new)));
    };
    while !(read && logged) {
        tokio::select! {
            end = &mut reading, if !read => {
                read = true;
                match end {
                    Ok(End::Closed) => within(&mut until, LAST_OUTPUT),
                    Ok(End::Broken(why)) => {
                        broken = Some(why);
                        break;
                    }
                    Ok(End::Unheard) | Err(_) => break,
                }
            }
            said = &mut logging, if !logged => {
                logged = true;
                log = said.unwrap_or_default();
                within(&mut until, LAST_OUTPUT);
            }
            asked = &mut stop, if !stopped => {
                stopped = true;
                within(&mut until, if asked.is_ok() { FINISH } else { FINISH_NOW });
            }
            _ = quit.wait_for(|quit| *quit), if !quitting => {
                quitting = true;
                shared.bye();
                within(&mut until, FINISH_NOW);
            }
            _ = sleep_until(until.unwrap_or_else(Instant::now)), if until.is_some() => break,
        }
    }
    processes.end();
    let _ = tokio::time::timeout(Duration::from_secs(1), processes.0.wait()).await;
    if !logged && !quitting {
        // Closed now, unless something got away with it.
        if let Ok(Ok(rest)) = tokio::time::timeout(LAST_LOG, &mut logging).await {
            log = rest;
        }
    }
    reading.abort();
    logging.abort();
    let why = match (broken, log.report) {
        (Some(why), _) => format!("The program was stopped: {why}"),
        (_, Some(report)) => report,
        _ if stopped || quitting => "The program was stopped.".into(),
        _ => "The program ended unexpectedly.".into(),
    };
    (why, log.waiting)
}

/// The guard, and through it the program and everything it started. Dropping it ends them.
struct Processes(Child);

impl Processes {
    fn end(&mut self) {
        // None: the guard was waited for, and its number may be that of another process by now.
        if let Some(_guard) = self.0.id() {
            // First the group: the guard alone would leave the program behind.
            #[cfg(unix)]
            crate::guard::end_group(_guard);
            let _ = self.0.start_kill();
        }
    }
}

impl Drop for Processes {
    fn drop(&mut self) {
        self.end();
    }
}

/// How reading the messages came to an end.
enum End {
    Closed,
    /// Nobody takes the events any more.
    Unheard,
    Broken(String),
}

struct Out {
    events: mpsc::Sender<Event>,
    stopping: watch::Receiver<bool>,
    /// Where answers go, and the number of the program there.
    tools: Option<(Arc<Tools>, u64)>,
}

impl Out {
    /// Waits until there is room, or drops the event once the program is being stopped. `false`
    /// when nobody takes events, although the program is not being stopped.
    async fn send(&mut self, event: Event) -> bool {
        let stopping = &mut self.stopping;
        let stop = async { stopping.wait_for(|stop| *stop).await.is_ok() };
        let sent = tokio::select! {
            biased;
            room = self.events.reserve() => room.map(|room| room.send(event)).is_ok(),
            _ = stop => true,
        };
        sent || *self.stopping.borrow()
    }
}

async fn read_messages(stdout: ChildStdout, mut out: Out) -> End {
    let mut from = BufReader::with_capacity(256 * 1024, stdout);
    loop {
        let event = match read(&mut from).await {
            Ok(Some((FromProgram::Answer { id }, bytes))) => {
                if let Some((tools, number)) = &out.tools {
                    tools.answered(*number, id, &bytes);
                }
                continue;
            }
            Ok(Some((message, bytes))) => Event::Message(message, bytes),
            Err(ReadError::Unusable { why, line, seq }) => Event::Unusable { why, line, seq },
            // Also in the middle of a message: the guard knows more about why.
            Ok(None) | Err(ReadError::Io(_)) => return End::Closed,
            Err(e) => return End::Broken(e.to_string()),
        };
        if !out.send(event).await {
            return End::Unheard;
        }
    }
}

/// What was read from stderr when it closed.
#[derive(Default)]
struct Log {
    /// Lines not passed on yet.
    waiting: VecDeque<String>,
    /// What the guard said at the end.
    report: Option<String>,
}

/// Passes on what the program writes to stderr. Never keeps the program waiting: when the events
/// are not taken, the oldest lines are dropped, as the last ones say why it failed.
async fn read_log(stderr: ChildStderr, events: mpsc::Sender<Event>) -> Log {
    let mut from = BufReader::new(stderr);
    let mut log = Log::default();
    // Outside the loop: what was read of a line stays when an event goes first.
    let mut line = Vec::new();
    loop {
        let mut limited = (&mut from).take(MAX_LOG_LINE - line.len() as u64);
        tokio::select! {
            read = limited.read_until(b'\n', &mut line) => {
                let end = !read.is_ok_and(|n| n > 0);
                if end && line.is_empty() {
                    return log;
                }
                let text = String::from_utf8_lossy(&line);
                let text = text.trim_end_matches(['\n', '\r']);
                if let Some(report) = text.strip_prefix(REPORT) {
                    log.report = Some(report.to_string());
                    return log;
                }
                if log.waiting.len() == MAX_LOG_LINES {
                    log.waiting.pop_front();
                }
                log.waiting.push_back(text.to_string());
                line.clear();
            }
            room = events.reserve(), if !log.waiting.is_empty() => match room {
                Ok(room) => {
                    if let Some(text) = log.waiting.pop_front() {
                        room.send(Event::Log(text));
                    }
                }
                Err(_) => log.waiting.clear(),
            },
        }
    }
}

/// Set once, when the app quits.
static QUITTING: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(false));
/// How many programs are not over yet.
static RUNNING: Mutex<usize> = Mutex::new(0);
static ONE_LESS: Condvar = Condvar::new();

struct Running;

impl Running {
    fn new() -> Self {
        *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        ONE_LESS.notify_all();
    }
}

/// Ends all programs, for when the app quits: says `bye` and waits up to 150 ms. What is left
/// then is ended by its guard as soon as the app is gone.
pub fn end_all() {
    QUITTING.send_replace(true);
    let running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = ONE_LESS.wait_timeout_while(running, QUIT, |running| *running > 0);
}
