//! Shared plumbing for CLI adapters: spawn, feed the prompt over stdin, parse
//! stdout line by line into events.
use crate::backend::{Input, Run, RunInput};
use crate::event::AgentEvent;
use crate::server::Access;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

/// How much of the end of stderr is kept for the error message.
const STDERR_KEEP: usize = 16 * 1024;

/// How long a finished turn waits for the CLI to start on a message that arrived as it ended.
const HOLD: Duration = Duration::from_secs(20);

/// How long a finished turn waits for the CLI to start on the report of a background subagent
/// or command that ended during it (the agent may also have read that report already).
const REPORT_HOLD: Duration = Duration::from_secs(3);

/// How long a cancelled CLI gets to end its background commands before it is killed.
const END_WAIT: Duration = Duration::from_secs(5);

/// The running CLIs by process id, and whether each has commands in the background. Killing one
/// that has leaves its commands running with nobody watching them, so it is asked to end.
static RUNNING: Mutex<BTreeMap<u32, bool>> = Mutex::new(BTreeMap::new());

fn running() -> MutexGuard<'static, BTreeMap<u32, bool>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes whether CLI `pid` has commands in the background.
fn note_commands(pid: Option<u32>, any: bool) {
    if let Some(pid) = pid {
        running().insert(pid, any);
    }
}

/// Asks the CLIs to end, which makes them end their commands too. False where the system
/// has no such request (Windows).
fn ask_to_end(pids: &[u32]) -> bool {
    if cfg!(not(unix)) || pids.is_empty() {
        return false;
    }
    std::process::Command::new("kill")
        .arg("-TERM")
        .args(pids.iter().map(u32::to_string))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Ends every running CLI. For when the app quits: they would otherwise work on unseen, or
/// wait for a background command, forever if that is a server.
pub fn end_all() {
    let pids: Vec<u32> = std::mem::take(&mut *running()).into_keys().collect();
    ask_to_end(&pids);
}

/// Encodes one message sent during a run as the CLI's stdin line.
pub(crate) type Encode = fn(&str) -> String;

/// Tracks messages sent into a running CLI, so the run ends only once each was read.
#[derive(Default)]
struct Steering {
    /// Written to stdin, not yet reported read by the CLI.
    pending: VecDeque<String>,
    /// A `Done` that came while messages were pending: the CLI will start another turn for them.
    held: Option<AgentEvent>,
    /// The CLI finished a turn with messages pending, so the next message it reports is one.
    between_turns: bool,
    /// Subagents at work, and whether each runs in the background.
    subagents: HashMap<String, bool>,
    /// How many shell commands run in the background.
    commands: usize,
    /// A background subagent or command ended since the CLI last started a turn.
    unreported: bool,
    /// The last turn is over and only subagents or commands kept the run going.
    waiting: bool,
    /// How long to keep `held`.
    hold: Duration,
}

impl Steering {
    fn background_work(&self) -> bool {
        !self.subagents.is_empty() || self.commands > 0
    }

    /// Something in the background ended. The CLI starts a turn for the last report. Should
    /// it not, the run ends here.
    fn hold_if_last(&mut self) {
        if self.waiting && !self.background_work() {
            self.held = Some(AgentEvent::Done {
                text: String::new(),
                is_error: false,
                session_id: None,
                cost_usd: None,
            });
            self.hold = HOLD;
        }
    }

    /// What to forward for one parsed event, and whether the run is over.
    fn on_event(&mut self, ev: AgentEvent) -> (Option<AgentEvent>, bool) {
        match ev {
            AgentEvent::InputUsed(text) => {
                let at = self
                    .pending
                    .iter()
                    .position(|p| *p == text)
                    .or_else(|| self.between_turns.then_some(0));
                // Anything else is the CLI echoing the first prompt.
                match at.and_then(|i| self.pending.remove(i)) {
                    Some(sent) => {
                        self.between_turns = false;
                        self.held = None;
                        (Some(AgentEvent::InputUsed(sent)), false)
                    }
                    None => (None, false),
                }
            }
            AgentEvent::Started { .. } => {
                self.held = None;
                self.unreported = false;
                // A message sent while the agent was free starts a turn of its own.
                self.between_turns |= self.waiting && !self.pending.is_empty();
                self.waiting = false;
                (Some(ev), false)
            }
            AgentEvent::SubagentStarted {
                ref id, background, ..
            } => {
                self.subagents.insert(id.clone(), background);
                if self.waiting {
                    self.held = None;
                }
                (Some(ev), false)
            }
            AgentEvent::SubagentDone { ref id, .. } => {
                if self.subagents.remove(id) == Some(true) {
                    self.unreported = true;
                }
                self.hold_if_last();
                (Some(ev), false)
            }
            AgentEvent::BackgroundCommands(ref now) => {
                let before = std::mem::replace(&mut self.commands, now.len());
                if self.commands < before {
                    self.unreported = true;
                    self.hold_if_last();
                } else if self.waiting && self.commands > 0 {
                    self.held = None;
                }
                (Some(ev), false)
            }
            AgentEvent::Done {
                text,
                is_error: false,
                session_id,
                ..
            } if self.background_work() => {
                // Whatever still runs when the turn ends is in the background now.
                self.subagents.values_mut().for_each(|b| *b = true);
                self.waiting = true;
                self.between_turns = !self.pending.is_empty();
                (Some(AgentEvent::TurnDone { text, session_id }), false)
            }
            AgentEvent::Done {
                is_error: false, ..
            } if !self.pending.is_empty() || self.unreported => {
                self.between_turns = !self.pending.is_empty();
                self.hold = if self.between_turns {
                    HOLD
                } else {
                    REPORT_HOLD
                };
                self.held = Some(ev);
                (None, false)
            }
            AgentEvent::Done { .. } | AgentEvent::Error(_) => {
                self.held = None;
                (Some(ev), true)
            }
            other => (Some(other), false),
        }
    }
}

async fn recv_opt(rx: &mut Option<mpsc::UnboundedReceiver<Input>>) -> Option<Input> {
    match rx {
        Some(rx) => rx.recv().await,
        None => None,
    }
}

/// Starts `cmd` (already configured with args, env and cwd) and streams the
/// events `parse` extracts from each stdout line. `name` is used in error text.
/// `parse` may keep state between lines (it is called in order, on one task).
pub(crate) fn spawn_cli(
    cmd: Command,
    name: &'static str,
    prompt: String,
    parse: impl FnMut(&str) -> Vec<AgentEvent> + Send + 'static,
) -> std::io::Result<Run> {
    spawn_inner(cmd, name, move || prompt, parse, None)
}

/// Like `spawn_cli`, but stdin stays open so more messages can be sent while the CLI works
/// (each written as `encode` makes it), and the stdin text is built by `prompt` on a blocking
/// worker thread (it may read files, such as attached images). The parser must report each
/// message the CLI reads as `InputUsed`. The run ends at the first `Done` with no message
/// still unread; then stdin is closed.
pub(crate) fn spawn_cli_steerable(
    cmd: Command,
    name: &'static str,
    prompt: impl FnOnce() -> String + Send + 'static,
    encode: Encode,
    parse: impl FnMut(&str) -> Vec<AgentEvent> + Send + 'static,
) -> std::io::Result<Run> {
    let (itx, irx) = mpsc::unbounded_channel();
    let run = spawn_inner(cmd, name, prompt, parse, Some((irx, encode)))?;
    Ok(run.with_input(RunInput {
        lines: itx,
        access: None,
    }))
}

/// Like `spawn_cli_steerable`, for an agent on a server: `parse` gets what it needs to answer the
/// agent's calls while it goes on.
pub(crate) fn spawn_cli_on_server<P>(
    cmd: Command,
    name: &'static str,
    prompt: impl FnOnce() -> String + Send + 'static,
    encode: Encode,
    access: Arc<Access>,
    parse: impl FnOnce(mpsc::UnboundedSender<Input>) -> P,
) -> std::io::Result<Run>
where
    P: FnMut(&str) -> Vec<AgentEvent> + Send + 'static,
{
    let (itx, irx) = mpsc::unbounded_channel();
    let run = spawn_inner(cmd, name, prompt, parse(itx.clone()), Some((irx, encode)))?;
    Ok(run.with_input(RunInput {
        lines: itx,
        access: Some(access),
    }))
}

fn spawn_inner(
    mut cmd: Command,
    name: &'static str,
    prompt: impl FnOnce() -> String + Send + 'static,
    mut parse: impl FnMut(&str) -> Vec<AgentEvent> + Send + 'static,
    steer: Option<(mpsc::UnboundedReceiver<Input>, Encode)>,
) -> std::io::Result<Run> {
    crate::exe::quiet(&mut cmd);
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;

    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, rx) = mpsc::channel(256);
    let pid = child.id();
    note_commands(pid, false);

    tokio::spawn(async move {
        let work = async {
            // Drain stderr all along: a CLI that writes more than a pipe holds (~64 KB) to stderr
            // would otherwise block, and its stdout would never end. Only the tail is kept.
            let stderr_task = tokio::spawn(async move {
                let mut kept: Vec<u8> = Vec::new();
                if let Some(mut e) = stderr {
                    let mut buf = [0u8; 8192];
                    while let Ok(n) = e.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        kept.extend_from_slice(&buf[..n]);
                        if kept.len() > STDERR_KEEP * 2 {
                            kept.drain(..kept.len() - STDERR_KEEP);
                        }
                    }
                }
                String::from_utf8_lossy(&kept).into_owned()
            });
            // Cancelling this (dropping the `Run`) must stop the stderr reader too.
            struct AbortOnDrop(tokio::task::AbortHandle);
            impl Drop for AbortOnDrop {
                fn drop(&mut self) {
                    self.0.abort();
                }
            }
            let _stderr_guard = AbortOnDrop(stderr_task.abort_handle());
            // Prompt goes over stdin so long transcripts never hit argv limits.
            let Ok(prompt) = tokio::task::spawn_blocking(prompt).await else {
                let _ = tx
                    .send(AgentEvent::Error("could not prepare the prompt".into()))
                    .await;
                return;
            };
            if let Some(s) = stdin.as_mut() {
                if s.write_all(prompt.as_bytes()).await.is_err() || s.flush().await.is_err() {
                    let _ = tx
                        .send(AgentEvent::Error("could not send prompt".into()))
                        .await;
                    return;
                }
            }
            let (mut input, encode) = match steer {
                Some((rx, encode)) => (Some(rx), Some(encode)),
                // Closing stdin tells the CLI the prompt is complete.
                None => {
                    stdin = None;
                    (None, None)
                }
            };
            let mut steering = Steering::default();
            let mut hold_until = tokio::time::Instant::now();
            let mut finished = false;
            if let Some(stdout) = stdout {
                let mut lines = BufReader::new(stdout).lines();
                loop {
                    let mut out = Vec::new();
                    let mut replies = Vec::new();
                    tokio::select! {
                        biased;
                        line = lines.next_line() => {
                            let Ok(Some(line)) = line else { break };
                            for ev in parse(&line) {
                                if let AgentEvent::Reply(line) = ev {
                                    replies.push(line);
                                    continue;
                                }
                                if let AgentEvent::BackgroundCommands(now) = &ev {
                                    note_commands(pid, !now.is_empty());
                                }
                                let (fwd, end) = steering.on_event(ev);
                                out.extend(fwd);
                                finished |= end;
                            }
                            if steering.held.is_some() && !finished {
                                hold_until = tokio::time::Instant::now() + steering.hold;
                            }
                        }
                        msg = recv_opt(&mut input), if input.is_some() && stdin.is_some() => {
                            match (msg, stdin.as_mut(), encode) {
                                (Some(sent), Some(s), Some(encode)) => {
                                    let (line, text) = match sent {
                                        Input::Message(text) => (encode(&text), Some(text)),
                                        Input::Answer(line) => (line, None),
                                    };
                                    if s.write_all(line.as_bytes()).await.is_ok()
                                        && s.flush().await.is_ok()
                                    {
                                        steering.pending.extend(text);
                                    }
                                }
                                _ => input = None,
                            }
                        }
                        _ = tokio::time::sleep_until(hold_until), if steering.held.is_some() => {
                            // The CLI did not start on the late message: end with the turn it gave.
                            out.extend(steering.held.take());
                            finished = true;
                        }
                    }
                    for line in replies {
                        if let Some(s) = stdin.as_mut() {
                            let _ = s.write_all(line.as_bytes()).await;
                            let _ = s.flush().await;
                        }
                    }
                    if finished {
                        // Ends the CLI's input; anything sent after this is never written.
                        stdin = None;
                        input = None;
                    }
                    for ev in out {
                        if tx.send(ev).await.is_err() {
                            return;
                        }
                    }
                }
            }
            drop(stdin);
            let status = child.wait().await;
            let err = stderr_task.await.unwrap_or_default();
            if !finished {
                let err = err.trim();
                let msg = if err.is_empty() {
                    format!("{name} exited without a result ({status:?})")
                } else {
                    err.to_string()
                };
                let _ = tx.send(AgentEvent::Error(msg)).await;
            }
        };
        tokio::select! {
            _ = work => {}
            // The `Run` was dropped.
            _ = tx.closed() => {}
        }
        if pid.and_then(|pid| running().remove(&pid)) == Some(true) {
            if let Some(pid) = child.id() {
                let asked = tokio::task::spawn_blocking(move || ask_to_end(&[pid])).await;
                if asked.unwrap_or(false) {
                    let _ = tokio::time::timeout(END_WAIT, child.wait()).await;
                }
            }
        }
        // Dropping `child` kills the CLI if it still runs.
    });
    Ok(Run::new(rx))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_cli_that_floods_stderr_still_finishes() {
        // 1 MB on stderr before the result: more than a pipe holds.
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "cat >/dev/null; head -c 1048576 /dev/zero | tr '\\0' e >&2; echo done",
        ]);
        let mut run = spawn_cli(cmd, "test", "prompt".into(), |line| {
            vec![AgentEvent::Done {
                text: line.to_owned(),
                is_error: false,
                session_id: None,
                cost_usd: None,
            }]
        })
        .unwrap();
        let ev = tokio::time::timeout(std::time::Duration::from_secs(10), run.recv())
            .await
            .expect("the run must not hang");
        assert!(matches!(ev, Some(AgentEvent::Done { text, .. }) if text == "done"));
    }

    /// A fake CLI: `start` / `used:<text>` / `done` lines become events.
    fn fake_parse(line: &str) -> Vec<AgentEvent> {
        if line == "start" {
            return vec![AgentEvent::Started {
                session_id: "s".into(),
            }];
        }
        if let Some(t) = line.strip_prefix("used:") {
            return vec![AgentEvent::InputUsed(t.into())];
        }
        if let Some(id) = line.strip_prefix("sub:") {
            return vec![AgentEvent::SubagentStarted {
                id: id.into(),
                title: String::new(),
                kind: String::new(),
                prompt: String::new(),
                background: true,
            }];
        }
        if let Some(id) = line.strip_prefix("subdone:") {
            return vec![AgentEvent::SubagentDone {
                id: id.into(),
                ok: true,
                report: None,
            }];
        }
        if let Some(n) = line.strip_prefix("commands:") {
            return vec![AgentEvent::BackgroundCommands(vec![
                "x".into();
                n.parse().unwrap()
            ])];
        }
        if line == "done" {
            return vec![AgentEvent::Done {
                text: String::new(),
                is_error: false,
                session_id: None,
                cost_usd: None,
            }];
        }
        vec![]
    }

    fn line(t: &str) -> String {
        format!("{t}\n")
    }

    async fn all_events(mut run: Run) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        let wait = std::time::Duration::from_secs(10);
        while let Some(ev) = tokio::time::timeout(wait, run.recv())
            .await
            .expect("no hang")
        {
            out.push(ev);
        }
        out
    }

    #[tokio::test]
    async fn a_message_sent_during_the_run_reaches_the_cli() {
        let mut cmd = Command::new("sh");
        // Echoes the first prompt (dropped), then the message sent mid-run.
        cmd.args([
            "-c",
            "read a; echo start; echo used:$a; read b; echo used:$b; echo done; read c; echo after",
        ]);
        let run = spawn_cli_steerable(cmd, "test", || line("first"), line, fake_parse).unwrap();
        assert!(run.input().unwrap().send("more"));
        let evs = all_events(run).await;
        assert!(matches!(&evs[0], AgentEvent::Started { .. }));
        assert_eq!(evs[1], AgentEvent::InputUsed("more".into()));
        assert!(matches!(evs[2], AgentEvent::Done { .. }));
        // stdin was closed at `done`, so `read c` ended the script without more output.
        assert_eq!(evs.len(), 3);
    }

    #[tokio::test]
    async fn a_message_left_unread_at_the_end_of_a_turn_gets_its_own_turn() {
        let mut cmd = Command::new("sh");
        // Finishes the first turn only after the second message arrived, then answers it.
        cmd.args([
            "-c",
            "read a; read b; echo done; echo start; echo used:$b; echo done",
        ]);
        let run = spawn_cli_steerable(cmd, "test", || line("first"), line, fake_parse).unwrap();
        assert!(run.input().unwrap().send("late"));
        let evs = all_events(run).await;
        assert!(matches!(&evs[0], AgentEvent::Started { .. }));
        assert_eq!(evs[1], AgentEvent::InputUsed("late".into()));
        assert!(matches!(evs[2], AgentEvent::Done { .. }));
        assert_eq!(evs.len(), 3, "the first turn's Done is not passed on");
    }

    fn kinds(evs: &[AgentEvent]) -> Vec<&'static str> {
        evs.iter()
            .map(|e| match e {
                AgentEvent::Started { .. } => "start",
                AgentEvent::SubagentStarted { .. } => "sub",
                AgentEvent::SubagentDone { .. } => "subdone",
                AgentEvent::BackgroundCommands(_) => "commands",
                AgentEvent::TurnDone { .. } => "turn",
                AgentEvent::Done { .. } => "done",
                _ => "other",
            })
            .collect()
    }

    #[tokio::test]
    async fn the_run_goes_on_until_background_subagents_reported() {
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "read a; echo start; echo sub:1; echo sub:2; echo done; echo subdone:1; echo start; \
             echo done; echo subdone:2; echo start; echo done; read c; echo after",
        ]);
        let run = spawn_cli_steerable(cmd, "test", || line("first"), line, fake_parse).unwrap();
        let evs = all_events(run).await;
        assert_eq!(
            kinds(&evs),
            [
                "start", "sub", "sub", "turn", "subdone", "start", "turn", "subdone", "start",
                "done"
            ]
        );
    }

    #[tokio::test]
    async fn a_subagent_ending_during_a_turn_still_gets_its_report_read() {
        let mut cmd = Command::new("sh");
        // The first `done` comes after the subagent ended; the CLI then starts a turn for it.
        cmd.args([
            "-c",
            "read a; echo start; echo sub:1; echo subdone:1; echo done; sleep 0.2; echo start; echo done",
        ]);
        let run = spawn_cli_steerable(cmd, "test", || line("first"), line, fake_parse).unwrap();
        let evs = all_events(run).await;
        assert_eq!(kinds(&evs), ["start", "sub", "subdone", "start", "done"]);
    }

    #[tokio::test]
    async fn the_run_goes_on_until_background_commands_reported() {
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "read a; echo start; echo commands:1; echo done; echo commands:0; echo start; \
             echo done; read c; echo after",
        ]);
        let run = spawn_cli_steerable(cmd, "test", || line("first"), line, fake_parse).unwrap();
        let evs = all_events(run).await;
        assert_eq!(
            kinds(&evs),
            ["start", "commands", "turn", "commands", "start", "done"]
        );
    }

    #[test]
    fn a_message_sent_while_only_commands_run_is_seen_as_read() {
        let mut s = Steering::default();
        s.on_event(AgentEvent::BackgroundCommands(vec!["server".into()]));
        let done = fake_parse("done").remove(0);
        assert!(matches!(
            s.on_event(done),
            (Some(AgentEvent::TurnDone { .. }), false)
        ));
        s.pending.push_back("/skill do it".into());
        s.on_event(fake_parse("start").remove(0));
        // The echo of a command does not match what was sent.
        let (fwd, end) = s.on_event(AgentEvent::InputUsed("<command-name>".into()));
        assert_eq!(fwd, Some(AgentEvent::InputUsed("/skill do it".into())));
        assert!(!end && s.pending.is_empty());
    }

    #[tokio::test]
    async fn dropping_the_run_ends_its_background_commands() {
        let dir = std::env::temp_dir().join(format!("agents-end-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ended = dir.join("ended");
        let mut cmd = Command::new("sh");
        // Like the CLI, this one cleans up when asked to end.
        cmd.args([
            "-c",
            "trap 'echo x > \"$0\"; exit' TERM; echo commands:1; while :; do sleep 0.05; done",
        ])
        .arg(&ended);
        let mut run = spawn_cli_steerable(cmd, "test", || line("a"), line, fake_parse).unwrap();
        assert!(matches!(
            run.recv().await,
            Some(AgentEvent::BackgroundCommands(_))
        ));
        drop(run);
        let gone = async {
            while !ended.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let in_time = tokio::time::timeout(Duration::from_secs(4), gone).await;
        std::fs::remove_dir_all(&dir).unwrap();
        in_time.expect("the CLI was asked to end, not killed");
    }

    #[test]
    fn a_foreground_subagent_does_not_delay_the_end() {
        let mut s = Steering::default();
        s.on_event(AgentEvent::SubagentStarted {
            id: "1".into(),
            title: String::new(),
            kind: String::new(),
            prompt: String::new(),
            background: false,
        });
        s.on_event(AgentEvent::SubagentDone {
            id: "1".into(),
            ok: true,
            report: None,
        });
        let done = fake_parse("done").remove(0);
        assert_eq!(s.on_event(done.clone()), (Some(done), true));
    }

    #[test]
    fn a_held_turn_is_released_by_the_echo_even_when_its_text_differs() {
        let mut s = Steering::default();
        s.pending.push_back("/skill do it".into());
        let done = AgentEvent::Done {
            text: String::new(),
            is_error: false,
            session_id: None,
            cost_usd: None,
        };
        assert_eq!(s.on_event(done.clone()), (None, false));
        // The CLI expands commands, so the echo does not match what was sent.
        let (fwd, end) = s.on_event(AgentEvent::InputUsed("<command-name>".into()));
        assert_eq!(fwd, Some(AgentEvent::InputUsed("/skill do it".into())));
        assert!(!end);
        assert_eq!(s.on_event(done.clone()), (Some(done), true));
    }

    #[test]
    fn the_first_prompt_echo_and_errors_pass_through_correctly() {
        let mut s = Steering::default();
        assert_eq!(
            s.on_event(AgentEvent::InputUsed("first".into())),
            (None, false)
        );
        s.pending.push_back("x".into());
        let err = AgentEvent::Done {
            text: "boom".into(),
            is_error: true,
            session_id: None,
            cost_usd: None,
        };
        // An error ends the run even with a message unread.
        assert_eq!(s.on_event(err.clone()), (Some(err), true));
    }

    #[tokio::test]
    async fn the_end_of_stderr_is_the_error_message() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "cat >/dev/null; echo 'it broke' >&2; exit 3"]);
        let mut run = spawn_cli(cmd, "test", String::new(), |_| vec![]).unwrap();
        assert!(matches!(run.recv().await, Some(AgentEvent::Error(m)) if m == "it broke"));
    }
}
