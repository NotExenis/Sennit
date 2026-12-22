//! Shared plumbing for CLI adapters: spawn, feed the prompt over stdin, parse
//! stdout line by line into events.
use crate::backend::{Run, RunInput};
use crate::event::AgentEvent;
use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

/// How much of the end of stderr is kept for the error message.
const STDERR_KEEP: usize = 16 * 1024;

/// How long a finished turn waits for the CLI to start on a message that arrived as it ended.
const HOLD: Duration = Duration::from_secs(20);

/// How long a finished turn waits for the CLI to start on the report of a background subagent
/// that ended during it (the agent may also have read that report already).
const REPORT_HOLD: Duration = Duration::from_secs(3);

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
    /// A background subagent ended since the CLI last started a turn.
    unreported: bool,
    /// The last turn is over and only subagents kept the run going.
    waiting: bool,
    /// How long to keep `held`.
    hold: Duration,
}

impl Steering {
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
                // The CLI starts a turn for the last report. Should it not, the run ends here.
                if self.waiting && self.subagents.is_empty() {
                    self.held = Some(AgentEvent::Done {
                        text: String::new(),
                        is_error: false,
                        session_id: None,
                        cost_usd: None,
                    });
                    self.hold = HOLD;
                }
                (Some(ev), false)
            }
            AgentEvent::Done {
                text,
                is_error: false,
                session_id,
                ..
            } if !self.subagents.is_empty() => {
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

async fn recv_opt(rx: &mut Option<mpsc::UnboundedReceiver<String>>) -> Option<String> {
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
    Ok(run.with_input(RunInput(itx)))
}

fn spawn_inner(
    mut cmd: Command,
    name: &'static str,
    prompt: impl FnOnce() -> String + Send + 'static,
    mut parse: impl FnMut(&str) -> Vec<AgentEvent> + Send + 'static,
    steer: Option<(mpsc::UnboundedReceiver<String>, Encode)>,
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

    let task = tokio::spawn(async move {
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
        // Aborting this task (dropping the `Run`) must stop the stderr reader too.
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
                tokio::select! {
                    biased;
                    line = lines.next_line() => {
                        let Ok(Some(line)) = line else { break };
                        for ev in parse(&line) {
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
                            (Some(text), Some(s), Some(encode)) => {
                                let line = encode(&text);
                                if s.write_all(line.as_bytes()).await.is_ok()
                                    && s.flush().await.is_ok()
                                {
                                    steering.pending.push_back(text);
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
    });
    Ok(Run::new(rx, task))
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
