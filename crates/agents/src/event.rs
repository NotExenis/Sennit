//! Provider-neutral events. The UI only ever sees these.
use crate::permissions::{Denial, Question};
use std::path::PathBuf;

/// Utilization of one rate-limit window, as a fraction (0.0 to 1.0).
#[derive(Debug, Clone, PartialEq)]
pub struct Usage {
    pub five_hour: Option<f64>,
    pub seven_day: Option<f64>,
    /// Unix seconds when each window resets.
    pub five_hour_resets_at: Option<i64>,
    pub seven_day_resets_at: Option<i64>,
    pub status: String,
}

/// A change the agent made to one file, with what is needed to show and undo it.
#[derive(Debug, Clone, PartialEq)]
pub struct FileChange {
    pub path: PathBuf,
    /// File content before the change, when the CLI reported it.
    pub original: Option<String>,
    /// The CLI said the agent created the file (so undoing the change removes it). A missing
    /// `original` alone never means that: the file may exist and the CLI just did not say.
    pub created: bool,
    /// Unified-diff style lines, each prefixed with ' ', '+' or '-'.
    pub diff: Vec<String>,
    /// The same change split into its separate hunks (empty when the CLI gave no patch).
    pub hunks: Vec<Hunk>,
}

/// One contiguous block of a change: its lines with context, prefixed ' ', '+' or '-'.
#[derive(Debug, Clone, PartialEq)]
pub struct Hunk {
    pub lines: Vec<String>,
}

impl Hunk {
    /// The block as it was before the change (context and removed lines).
    pub fn old_lines(&self) -> Vec<&str> {
        self.lines
            .iter()
            .filter(|l| !l.starts_with('+'))
            .map(|l| l.get(1..).unwrap_or(""))
            .collect()
    }

    /// The block as it is after the change (context and added lines).
    pub fn new_lines(&self) -> Vec<&str> {
        self.lines
            .iter()
            .filter(|l| !l.starts_with('-'))
            .map(|l| l.get(1..).unwrap_or(""))
            .collect()
    }

    /// Undoes just this hunk in `text` (the file as it is now): finds the block the change
    /// produced and puts the old block back. Fails, leaving the text alone, if the block is
    /// gone (the file changed since) or appears more than once (it cannot be told apart).
    pub fn revert_in(&self, text: &str) -> Result<String, &'static str> {
        let new = self.new_lines();
        let old = self.old_lines();
        if new.is_empty() {
            return Err("This change has no lines to locate.");
        }
        let crlf = text.contains("\r\n");
        let lines: Vec<&str> = text.split('\n').collect();
        let matches: Vec<usize> = (0..lines.len().saturating_sub(new.len() - 1))
            .filter(|&i| {
                new.iter()
                    .enumerate()
                    .all(|(k, n)| lines[i + k].trim_end_matches('\r') == *n)
            })
            .collect();
        let at = match matches.as_slice() {
            [one] => *one,
            [] => return Err("The file changed since, so this change cannot be found any more."),
            _ => return Err("This change appears more than once, so it cannot be told apart."),
        };
        let eol = if crlf { "\r" } else { "" };
        let mut out: Vec<String> = lines[..at].iter().map(|l| l.to_string()).collect();
        out.extend(old.iter().map(|l| format!("{l}{eol}")));
        out.extend(lines[at + new.len()..].iter().map(|l| l.to_string()));
        Ok(out.join("\n"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    /// CLI session started; the id can be used to resume it on the same account.
    Started {
        session_id: String,
    },
    /// The model id this turn runs on, as the CLI reports it.
    Model(String),
    /// Tokens the conversation takes up now (what the model read for its latest step).
    ContextSize(u64),
    TextDelta(String),
    Usage(Usage),
    /// The agent started using a tool (`summary` is e.g. a file path or command).
    ToolUse {
        id: String,
        name: String,
        summary: String,
    },
    /// A tool finished. `change` is set when it modified a file.
    ToolResult {
        id: String,
        is_error: bool,
        change: Option<FileChange>,
    },
    /// The agent waits for the user's answer to this (`RunInput::answer`). Only with
    /// `RunRequest::ask`.
    Asks(Question),
    /// The question with this id needs no answer any more.
    AskEnded(String),
    /// Calls the CLI refused because they were not allowed; sent just before `Done`.
    Denied(Vec<Denial>),
    /// A message sent with `RunInput::send` during the run reached the agent (the text is
    /// what was sent). What streams after this answers it too.
    InputUsed(String),
    /// The agent handed a task to a subagent. `id` names it in the events below. It may come
    /// again for the same `id` when the subagent is given more work.
    SubagentStarted {
        id: String,
        title: String,
        /// The kind of subagent, e.g. "Explore" (empty when unknown).
        kind: String,
        prompt: String,
        /// The agent does not wait for it.
        background: bool,
    },
    /// Something a subagent did: `TextDelta` (a whole block of text), `ToolUse` or
    /// `ToolResult`.
    Subagent {
        id: String,
        event: Box<AgentEvent>,
    },
    /// A subagent ended. `report` is its final answer, when the CLI gave it.
    SubagentDone {
        id: String,
        ok: bool,
        report: Option<String>,
    },
    /// The shell commands now running in the background, by their descriptions. Sent whenever
    /// that changes. The agent hears of it when one ends.
    BackgroundCommands(Vec<String>),
    /// The reply is complete, but subagents or commands still work in the background. The run
    /// goes on: the agent replies again (after a new `Started`) when they report back.
    TurnDone {
        text: String,
        session_id: Option<String>,
    },
    /// Terminal event: the turn finished.
    Done {
        text: String,
        is_error: bool,
        session_id: Option<String>,
        cost_usd: Option<f64>,
    },
    /// Terminal event: the run failed before finishing.
    Error(String),
}

/// One turn to run on one account.
#[derive(Debug, Clone)]
pub struct RunRequest {
    /// The account's isolated CLI config directory.
    pub config_dir: PathBuf,
    pub prompt: String,
    /// Continue an existing CLI session (same account only).
    pub resume: Option<String>,
    pub cwd: Option<PathBuf>,
    /// Let the agent edit files in `cwd` without asking (`--permission-mode acceptEdits`).
    pub allow_edits: bool,
    /// Provider-specific model id or alias; `None` uses the CLI's default. Ignored unless
    /// `models::is_valid_id` accepts it.
    pub model: Option<String>,
    /// Effort level (see `models::CLAUDE_EFFORTS` / `CODEX_EFFORTS`); `None` uses the CLI's
    /// default. Cursor ignores it (its model ids carry the effort).
    pub effort: Option<String>,
    /// Tool patterns the agent may use without asking (Claude `--allowedTools`). Rules that
    /// would allow removals are dropped.
    pub allowed_tools: Vec<String>,
    /// The user can answer questions while the turn runs (`AgentEvent::Asks`). Claude only,
    /// and only if the installed CLI can.
    pub ask: bool,
    /// Removal commands the user approved for this turn. Removals of that kind (e.g. `rm`)
    /// are not denied up front in this turn; every other kind still is.
    pub approved_removals: Vec<String>,
    /// Let the agent run shell commands (Cursor `--force`; only with `allow_edits`).
    pub allow_shell: bool,
    /// Standing instructions for the agent (empty = none). Claude gets them as an extra
    /// system prompt; Cursor gets them in front of the first prompt of a new session.
    pub instructions: String,
    /// File with extra MCP servers for the CLI (see `mcp::write_claude_config`). Claude only;
    /// Cursor ignores it.
    pub mcp_config: Option<PathBuf>,
    /// The app's own MCP servers for this turn, on top of that file. Claude only.
    pub mcp_own: Vec<crate::mcp::McpServer>,
    /// Claude options the chat was started with (see `options::parse`). Claude only.
    pub extra_args: Vec<String>,
    /// Image files the model should see with this prompt (see `images::is_image`). Claude
    /// gets them inline, Codex as `--image` arguments; Cursor ignores them.
    pub images: Vec<PathBuf>,
}

#[cfg(test)]
mod hunk_tests {
    use super::Hunk;

    fn hunk(lines: &[&str]) -> Hunk {
        Hunk {
            lines: lines.iter().map(|l| l.to_string()).collect(),
        }
    }

    #[test]
    fn reverts_one_hunk_and_keeps_the_rest() {
        let h = hunk(&[" a", "-b", "+B", " c"]);
        assert_eq!(h.old_lines(), ["a", "b", "c"]);
        assert_eq!(h.new_lines(), ["a", "B", "c"]);
        assert_eq!(h.revert_in("x\na\nB\nc\ny\n").unwrap(), "x\na\nb\nc\ny\n");
        assert_eq!(h.revert_in("a\r\nB\r\nc\r\n").unwrap(), "a\r\nb\r\nc\r\n");
    }

    #[test]
    fn refuses_when_the_block_is_gone_or_ambiguous() {
        let h = hunk(&["-b", "+B"]);
        assert!(h.revert_in("nothing here\n").is_err());
        assert!(h.revert_in("B\nz\nB\n").is_err());
        assert!(hunk(&["-gone"]).revert_in("x\n").is_err());
    }

    #[test]
    fn reverts_an_added_block_to_nothing() {
        let h = hunk(&["+new1", "+new2"]);
        assert_eq!(h.revert_in("a\nnew1\nnew2\nb\n").unwrap(), "a\nb\n");
    }
}
