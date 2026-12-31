//! OpenAI Codex CLI adapter (`codex exec --json`), signed in with a ChatGPT plan.
//!
//! Each account runs with `CODEX_HOME=<account dir>`. Codex stores the login either in
//! `<CODEX_HOME>/auth.json` or in the system keyring under a key derived from the
//! `CODEX_HOME` path, so accounts stay separate either way. We never read credentials,
//! and API keys in the environment are removed so a run can never bill an API account.
//!
//! The event stream (JSON Lines) has `thread.started`, `turn.started`, `item.started`,
//! `item.updated`, `item.completed`, `turn.completed`, `turn.failed` and `error`. Agent
//! messages arrive whole (no token deltas). File changes carry only a path and a kind,
//! never the previous content, so only created files are reported as revertible changes.
use crate::backend::{AgentBackend, Run};
use crate::event::{tool_text, AgentEvent, FileChange, RunRequest};
use crate::process::spawn_cli;
use serde_json::Value;
use std::path::{Path, PathBuf};
use tokio::process::Command;

mod usage;
pub use usage::fetch_usage;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not run `codex`: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("{0}")]
    Usage(String),
    #[error("login did not complete")]
    LoginFailed,
    #[error("OpenAI's Codex CLI is not installed. Install it with `npm install -g @openai/codex`, then try again.")]
    NotInstalled,
}

/// Environment variables that would make Codex use an API key (API billing) instead of
/// the signed-in ChatGPT account.
const API_KEY_VARS: [&str; 2] = ["OPENAI_API_KEY", "CODEX_API_KEY"];

/// Created files larger than this are listed without their content.
const MAX_PREVIEW_BYTES: u64 = 256 * 1024;

fn program() -> PathBuf {
    crate::exe::program("codex")
}

/// Whether the Codex CLI is installed.
pub fn is_installed() -> bool {
    crate::exe::find_program("codex").is_some()
}

/// A `codex` command for one account: its own `CODEX_HOME`, no API keys.
fn command(dir: &Path) -> Command {
    let mut cmd = Command::new(program());
    cmd.env("CODEX_HOME", dir).env("NO_COLOR", "1");
    for var in API_KEY_VARS {
        cmd.env_remove(var);
    }
    crate::exe::quiet(&mut cmd);
    cmd
}

/// Runs `codex login` (ChatGPT sign-in in the browser); resolves when the CLI exits.
pub async fn login(dir: &Path) -> Result<(), Error> {
    if !is_installed() {
        return Err(Error::NotInstalled);
    }
    // Codex requires CODEX_HOME to exist.
    std::fs::create_dir_all(dir)?;
    let mut cmd = command(dir);
    cmd.arg("login").kill_on_drop(true);
    let status = crate::exe::detached(&mut cmd).status().await?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::LoginFailed)
    }
}

/// Whether the account dir holds a login (`codex login status` exits 0 when signed in).
/// Its output is not read: it can describe the credential.
pub async fn is_logged_in(dir: &Path) -> Result<bool, Error> {
    if !dir.is_dir() {
        return Ok(false);
    }
    let status = command(dir)
        .args(["login", "status"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await?;
    Ok(status.success())
}

/// Runs prompts through `codex exec --json`.
pub struct CodexBackend;

impl AgentBackend for CodexBackend {
    fn start(&self, req: RunRequest) -> std::io::Result<Run> {
        std::fs::create_dir_all(&req.config_dir)?;
        let mut cmd = command(&req.config_dir);
        cmd.args(exec_args(&req));
        if let Some(cwd) = &req.cwd {
            cmd.current_dir(cwd);
        }
        let message = req.mode.tell(&req.prompt);
        let prompt = if req.resume.is_none() && !req.instructions.trim().is_empty() {
            format!(
                "Standing instructions:\n{}\n\n{}",
                req.instructions.trim(),
                message
            )
        } else {
            message
        };
        let mut parser = Parser::new(req.cwd.clone());
        spawn_cli(cmd, "codex", prompt, move |line| parser.line(line))
    }
}

/// The arguments after `codex`. Options come before `resume`, which takes the session id;
/// the final `-` reads the prompt from stdin.
fn exec_args(req: &RunRequest) -> Vec<String> {
    let mut a: Vec<String> = ["exec", "--json", "--skip-git-repo-check"]
        .map(str::to_owned)
        .into();
    let sandbox = if req.edits_freely() {
        "workspace-write"
    } else {
        "read-only"
    };
    a.extend(["--sandbox".into(), sandbox.into()]);
    if let Some(cwd) = &req.cwd {
        a.extend(["--cd".into(), cwd.to_string_lossy().into_owned()]);
    }
    let valid = |v: &Option<String>| v.clone().filter(|v| crate::models::is_valid_id(v));
    if let Some(model) = valid(&req.model) {
        a.extend(["--model".into(), model]);
    }
    if let Some(effort) = valid(&req.effort) {
        // A TOML value; valid ids never contain a quote.
        a.extend(["-c".into(), format!("model_reasoning_effort=\"{effort}\"")]);
    }
    for image in &req.images {
        // `=` form: the flag takes several values and would swallow the final `-`.
        a.push(format!("--image={}", image.to_string_lossy()));
    }
    if let Some(id) = &req.resume {
        a.extend(["resume".into(), id.clone()]);
    }
    a.push("-".into());
    a
}

/// Turns stdout lines into events. Unknown or malformed lines are ignored: the output
/// format is not a stable contract.
struct Parser {
    cwd: Option<PathBuf>,
    /// Whether an agent message was already sent this turn (later ones get a separator).
    said: bool,
}

impl Parser {
    fn new(cwd: Option<PathBuf>) -> Self {
        Self { cwd, said: false }
    }

    fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return vec![];
        };
        match v["type"].as_str() {
            Some("thread.started") => v["thread_id"]
                .as_str()
                .map(|id| AgentEvent::Started {
                    session_id: id.to_owned(),
                })
                .into_iter()
                .collect(),
            Some("item.started") => self.item_started(&v["item"]),
            Some("item.completed") => self.item_completed(&v["item"]),
            // The streamed messages already hold the reply; the UI uses them when `text` is empty.
            Some("turn.completed") => vec![AgentEvent::Done {
                text: String::new(),
                is_error: false,
                session_id: None,
                cost_usd: None,
            }],
            Some("turn.failed") => vec![AgentEvent::Error(message_or(
                &v["error"]["message"],
                "Codex reported an error.",
            ))],
            Some("error") => vec![AgentEvent::Error(message_or(
                &v["message"],
                "Codex reported an error.",
            ))],
            _ => vec![],
        }
    }

    fn item_started(&mut self, item: &Value) -> Vec<AgentEvent> {
        let Some(id) = item["id"].as_str() else {
            return vec![];
        };
        match tool_card(item) {
            Some((name, summary)) => vec![AgentEvent::ToolUse {
                id: id.to_owned(),
                name,
                summary,
                input: tool_input(item),
            }],
            None => vec![],
        }
    }

    fn item_completed(&mut self, item: &Value) -> Vec<AgentEvent> {
        let Some(id) = item["id"].as_str().map(str::to_owned) else {
            return vec![];
        };
        match item["type"].as_str() {
            Some("agent_message") => {
                let text = item["text"].as_str().unwrap_or("").trim();
                if text.is_empty() {
                    return vec![];
                }
                let sep = if self.said { "\n\n" } else { "" };
                self.said = true;
                vec![AgentEvent::TextDelta(format!("{sep}{text}"))]
            }
            Some("reasoning") => {
                let text = item["text"].as_str().unwrap_or("").trim();
                (!text.is_empty())
                    .then(|| AgentEvent::Thinking(format!("{text}\n\n")))
                    .into_iter()
                    .collect()
            }
            // File changes are only ever reported as completed, so they get their card here.
            Some("file_change") => {
                let ok = item["status"] == "completed";
                let mut out = Vec::new();
                for (i, c) in item["changes"].as_array().into_iter().flatten().enumerate() {
                    let Some(path) = c["path"].as_str() else {
                        continue;
                    };
                    let kind = c["kind"].as_str().unwrap_or("update");
                    let card = format!("{id}-{i}");
                    out.push(AgentEvent::ToolUse {
                        id: card.clone(),
                        name: change_verb(kind).into(),
                        summary: format!("{} {}", change_verb(kind), one_line(path)),
                        input: path.to_owned(),
                    });
                    let change = (ok && kind == "add").then(|| self.created_file(path));
                    out.push(AgentEvent::ToolResult {
                        id: card,
                        is_error: !ok,
                        change,
                        output: String::new(),
                    });
                }
                out
            }
            Some("command_execution") => vec![AgentEvent::ToolResult {
                id,
                is_error: item["status"] != "completed"
                    || item["exit_code"].as_i64().is_some_and(|c| c != 0),
                change: None,
                output: tool_text(item["aggregated_output"].as_str().unwrap_or("")),
            }],
            Some("mcp_tool_call") | Some("web_search") => vec![AgentEvent::ToolResult {
                id,
                is_error: item["status"] == "failed" || !item["error"].is_null(),
                change: None,
                output: mcp_output(item),
            }],
            _ => vec![],
        }
    }

    /// A file the agent created: reverting it means deleting it, which `original: None` says.
    fn created_file(&self, path: &str) -> FileChange {
        let p = PathBuf::from(path);
        let full = match (&self.cwd, p.is_relative()) {
            (Some(cwd), true) => cwd.join(&p),
            _ => p.clone(),
        };
        let diff = std::fs::metadata(&full)
            .ok()
            .filter(|m| m.is_file() && m.len() <= MAX_PREVIEW_BYTES)
            .and_then(|_| std::fs::read_to_string(&full).ok())
            .map(|t| t.lines().map(|l| format!("+{l}")).collect())
            .unwrap_or_default();
        FileChange {
            path: full,
            original: None,
            created: true,
            diff,
            hunks: Vec::new(),
        }
    }
}

/// The card shown when a tool starts, for the items that have a start event.
fn tool_card(item: &Value) -> Option<(String, String)> {
    match item["type"].as_str()? {
        "command_execution" => {
            let cmd = unwrap_shell(item["command"].as_str().unwrap_or(""));
            Some(("Bash".into(), format!("Run {}", one_line(&cmd))))
        }
        "mcp_tool_call" => {
            let server = item["server"].as_str().unwrap_or("mcp");
            let tool = item["tool"].as_str().unwrap_or("tool");
            Some(("Mcp".into(), format!("{server}: {tool}")))
        }
        "web_search" => {
            let q = item["query"].as_str().unwrap_or("");
            Some(("WebSearch".into(), format!("Search {}", one_line(q))))
        }
        _ => None,
    }
}

/// What a started item was given, whole.
fn tool_input(item: &Value) -> String {
    match item["type"].as_str() {
        Some("command_execution") => {
            tool_text(&unwrap_shell(item["command"].as_str().unwrap_or("")))
        }
        Some("mcp_tool_call") if !item["arguments"].is_null() => {
            tool_text(&item["arguments"].to_string())
        }
        _ => tool_text(item["query"].as_str().unwrap_or("")),
    }
}

/// The text an MCP tool returned, or why it failed.
fn mcp_output(item: &Value) -> String {
    if let Some(e) = item["error"]["message"].as_str() {
        return tool_text(e);
    }
    let blocks = item["result"]["content"].as_array().into_iter().flatten();
    let texts: Vec<&str> = blocks.filter_map(|b| b["text"].as_str()).collect();
    tool_text(&texts.join("\n"))
}

fn change_verb(kind: &str) -> &'static str {
    match kind {
        "add" => "Create",
        "delete" => "Delete",
        _ => "Edit",
    }
}

/// Codex runs commands as `bash -lc '<script>'`; show the script.
fn unwrap_shell(cmd: &str) -> String {
    let c = cmd.trim();
    for prefix in ["/bin/bash -lc ", "bash -lc ", "/bin/sh -c ", "sh -c "] {
        if let Some(rest) = c.strip_prefix(prefix) {
            let rest = rest.trim();
            for q in ['\'', '"'] {
                if let Some(inner) = rest.strip_prefix(q).and_then(|r| r.strip_suffix(q)) {
                    return inner.to_owned();
                }
            }
            return rest.to_owned();
        }
    }
    c.to_owned()
}

/// Whitespace collapsed and cut to 120 characters, for a card.
fn one_line(s: &str) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.chars().take(120).collect()
}

fn message_or(v: &Value, fallback: &str) -> String {
    v.as_str()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

// The `codex_*.jsonl` fixtures were written from the event types in the Codex source
// (`codex-rs/exec/src/exec_events.rs`), not recorded from a real run. Replace them with
// scrubbed recordings once a signed-in CLI is available (see `tests/codex_live.rs`).
#[cfg(test)]
mod tests {
    use super::{exec_args, unwrap_shell, Parser};
    use crate::event::{AgentEvent, RunRequest};
    use std::path::PathBuf;

    fn events(raw: &str, cwd: Option<PathBuf>) -> Vec<AgentEvent> {
        let mut p = Parser::new(cwd);
        raw.lines().flat_map(|l| p.line(l)).collect()
    }

    fn text(events: &[AgentEvent]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::TextDelta(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    fn request(resume: Option<&str>, allow_edits: bool) -> RunRequest {
        RunRequest {
            config_dir: "/acc".into(),
            prompt: "hi".into(),
            resume: resume.map(str::to_owned),
            cwd: Some("/work".into()),
            allow_edits,
            mode: Default::default(),
            model: None,
            effort: None,
            allowed_tools: Vec::new(),
            ask: false,
            todos: false,
            approved_removals: Vec::new(),
            allow_shell: false,
            instructions: String::new(),
            mcp_config: None,
            mcp_own: Vec::new(),
            panes: None,
            server: None,
            extra_args: Vec::new(),
            images: Vec::new(),
        }
    }

    #[test]
    fn parses_a_basic_turn() {
        let ev = events(include_str!("../tests/fixtures/codex_basic.jsonl"), None);
        assert!(
            matches!(ev.first(), Some(AgentEvent::Started { session_id }) if session_id == "0199a213-81c0-7800-8aa1-bbab2a035a53")
        );
        assert_eq!(text(&ev), "Hello there, nice to meet you.");
        assert!(matches!(
            ev.last(),
            Some(AgentEvent::Done {
                is_error: false,
                ..
            })
        ));
    }

    #[test]
    fn parses_commands_and_file_changes() {
        let dir = std::env::temp_dir().join(format!("codex-parse-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "first\nsecond\n").unwrap();
        let ev = events(
            include_str!("../tests/fixtures/codex_tools.jsonl"),
            Some(dir.clone()),
        );
        let cards: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolUse { summary, .. } => Some(summary.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            cards,
            [
                "Run ls -la",
                "Run cat missing.txt",
                "Edit src/main.rs",
                "Create notes.txt"
            ]
        );
        let results: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolResult {
                    is_error, change, ..
                } => Some((*is_error, change.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(results.len(), 4);
        let said: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolUse { input, .. } => Some(input.as_str()),
                AgentEvent::ToolResult { output, .. } => Some(output.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(said[..2], ["ls -la", "total 8\nsrc"]);
        assert!(said[3].contains("No such file"));
        assert!(!results[0].0, "ls succeeded");
        assert!(results[1].0, "non-zero exit is an error");
        assert_eq!(results[2].1, None, "edits carry no original, so no change");
        let created = results[3].1.as_ref().expect("created file is a change");
        assert_eq!(created.path, dir.join("notes.txt"));
        assert_eq!(created.original, None);
        assert!(created.created);
        assert_eq!(created.diff, ["+first", "+second"]);
        // Two agent messages, separated.
        assert_eq!(
            text(&ev),
            "Let me look at the files.\n\nDone: I edited main.rs and created notes.txt."
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_turn_is_an_error() {
        let ev = events(include_str!("../tests/fixtures/codex_failed.jsonl"), None);
        assert!(
            matches!(ev.last(), Some(AgentEvent::Error(m)) if m.contains("usage limit")),
            "{ev:?}"
        );
    }

    #[test]
    fn ignores_garbage_and_unknown() {
        let mut p = Parser::new(None);
        assert!(p.line("not json").is_empty());
        assert!(p.line(r#"{"type":"something.new"}"#).is_empty());
        assert!(p.line(r#"{"type":"turn.started"}"#).is_empty());
        assert!(p
            .line(
                r#"{"type":"item.completed","item":{"id":"x","type":"something_new","text":"hm"}}"#
            )
            .is_empty());
        assert!(p
            .line(r#"{"type":"item.completed","item":{"type":"agent_message","text":"no id"}}"#)
            .is_empty());
        assert!(p.line(r#"{"type":"item.started"}"#).is_empty());
    }

    #[test]
    fn builds_exec_arguments() {
        let a = exec_args(&request(None, false));
        assert_eq!(
            a,
            [
                "exec",
                "--json",
                "--skip-git-repo-check",
                "--sandbox",
                "read-only",
                "--cd",
                "/work",
                "-"
            ]
        );
        let a = exec_args(&request(Some("abc"), true));
        assert!(a.windows(2).any(|w| w == ["--sandbox", "workspace-write"]));
        assert_eq!(&a[a.len() - 3..], ["resume", "abc", "-"]);
    }

    #[test]
    fn passes_model_and_effort_before_resume() {
        let mut req = request(Some("abc"), false);
        req.model = Some("gpt-5.5".into());
        req.effort = Some("high".into());
        let a = exec_args(&req);
        assert!(a.windows(2).any(|w| w == ["--model", "gpt-5.5"]));
        assert!(a
            .windows(2)
            .any(|w| w == ["-c", "model_reasoning_effort=\"high\""]));
        assert_eq!(&a[a.len() - 3..], ["resume", "abc", "-"]);

        req.model = Some("--dangerous".into());
        req.effort = Some("high\" x=\"y".into());
        let a = exec_args(&req);
        assert!(!a.iter().any(|x| x == "--model" || x == "-c"));
    }

    #[test]
    fn passes_images_one_per_flag_before_resume() {
        let mut req = request(Some("abc"), false);
        req.images = vec!["/tmp/a b.png".into(), "/tmp/c.jpg".into()];
        let a = exec_args(&req);
        let images: Vec<&String> = a.iter().filter(|x| x.starts_with("--image")).collect();
        assert_eq!(images, ["--image=/tmp/a b.png", "--image=/tmp/c.jpg"]);
        assert_eq!(&a[a.len() - 3..], ["resume", "abc", "-"]);
    }

    #[test]
    fn unwraps_shell_commands() {
        assert_eq!(unwrap_shell("bash -lc 'ls -la'"), "ls -la");
        assert_eq!(unwrap_shell("/bin/bash -lc \"cat a\""), "cat a");
        assert_eq!(unwrap_shell("git status"), "git status");
    }
}
