//! Shared plumbing for CLI adapters: spawn, feed the prompt over stdin, parse
//! stdout line by line into events.
use crate::backend::Run;
use crate::event::AgentEvent;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

/// How much of the end of stderr is kept for the error message.
const STDERR_KEEP: usize = 16 * 1024;

/// Starts `cmd` (already configured with args, env and cwd) and streams the
/// events `parse` extracts from each stdout line. `name` is used in error text.
/// `parse` may keep state between lines (it is called in order, on one task).
pub(crate) fn spawn_cli(
    cmd: Command,
    name: &'static str,
    prompt: String,
    parse: impl FnMut(&str) -> Vec<AgentEvent> + Send + 'static,
) -> std::io::Result<Run> {
    spawn_cli_with(cmd, name, move || prompt, parse)
}

/// Like `spawn_cli`, but the stdin text is built by `prompt` on a blocking worker thread
/// (it may read files, such as attached images).
pub(crate) fn spawn_cli_with(
    mut cmd: Command,
    name: &'static str,
    prompt: impl FnOnce() -> String + Send + 'static,
    mut parse: impl FnMut(&str) -> Vec<AgentEvent> + Send + 'static,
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
        if let Some(mut stdin) = stdin.take() {
            if stdin.write_all(prompt.as_bytes()).await.is_err() {
                let _ = tx
                    .send(AgentEvent::Error("could not send prompt".into()))
                    .await;
                return;
            }
        }
        let mut finished = false;
        if let Some(stdout) = stdout {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                for ev in parse(&line) {
                    finished |= matches!(ev, AgentEvent::Done { .. } | AgentEvent::Error(_));
                    if tx.send(ev).await.is_err() {
                        return;
                    }
                }
            }
        }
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

    #[tokio::test]
    async fn the_end_of_stderr_is_the_error_message() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "cat >/dev/null; echo 'it broke' >&2; exit 3"]);
        let mut run = spawn_cli(cmd, "test", String::new(), |_| vec![]).unwrap();
        assert!(matches!(run.recv().await, Some(AgentEvent::Error(m)) if m == "it broke"));
    }
}
