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

    /// This hunk as separate ones for each function, class or other outermost block it
    /// touches, each of which can be undone alone and in any order. Agents often write several
    /// at once. What changed inside one block stays together.
    pub fn split(self) -> Vec<Hunk> {
        let text = |i: usize| self.lines[i].get(1..).unwrap_or("");
        let blank = |i: usize| text(i).trim().is_empty();
        let kind = |i: usize| self.lines[i].chars().next().unwrap_or(' ');
        let indent = |i: usize| text(i).len() - text(i).trim_start().len();
        let count = self.lines.len();
        let Some(outermost) = (0..count).filter(|&i| !blank(i)).map(indent).min() else {
            return vec![self];
        };
        // A block starts at the blank lines above its first line.
        let mut starts = vec![0];
        for i in 1..count {
            if blank(i) || !blank(i - 1) || indent(i) > outermost {
                continue;
            }
            let mut start = i - 1;
            while start > 0 && blank(start - 1) {
                start -= 1;
            }
            // Lines that replace others belong with those.
            let run = |from: usize, step: isize| {
                std::iter::successors(Some(from), move |&k| k.checked_add_signed(step))
                    .take_while(|&k| k < count && kind(k) != ' ')
                    .any(|k| kind(k) == '-')
            };
            if start > 0 && !run(start, 1) && !(kind(start) != ' ' && run(start - 1, -1)) {
                starts.push(start);
            }
        }
        starts.push(count);
        // First and last changed line of each block. Blank lines alone go with the block
        // before them, or with the first one.
        let mut changes: Vec<(usize, usize)> = Vec::new();
        let mut waiting = None;
        for block in starts.windows(2) {
            let changed = || (block[0]..block[1]).filter(|&i| kind(i) != ' ');
            let (Some(first), Some(last)) = (changed().next(), changed().next_back()) else {
                continue;
            };
            if changed().all(blank) {
                match changes.last_mut() {
                    Some(before) => before.1 = last,
                    None => waiting = waiting.or(Some(first)),
                }
            } else {
                changes.push((waiting.take().unwrap_or(first), last));
            }
        }
        if changes.len() < 2 {
            return vec![self];
        }
        // With the unchanged lines around it, as a diff has them.
        let context = |i: &usize| kind(*i) == ' ';
        changes
            .into_iter()
            .map(|(first, last)| {
                let before = (0..first).rev().take_while(context).take(3).count();
                let after = (last + 1..count).take_while(context).take(3).count();
                Hunk {
                    lines: self.lines[first - before..=last + after].to_vec(),
                }
            })
            .collect()
    }
}

/// How far a step of the agent's to-do list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoState {
    Open,
    Doing,
    Done,
}

/// One step of the agent's to-do list.
#[derive(Debug, Clone, PartialEq)]
pub struct Todo {
    pub id: String,
    pub title: String,
    pub state: TodoState,
}

/// A change to the agent's to-do list, which some CLIs report whole and others step by step.
#[derive(Debug, Clone, PartialEq)]
pub enum TodoChange {
    All(Vec<Todo>),
    Add(Todo),
    Rename(String, String),
    State(String, TodoState),
    Remove(String),
}

impl TodoChange {
    /// Makes the change in `list`. One about a step that is not in it changes nothing.
    pub fn apply(self, list: &mut Vec<Todo>) {
        match self {
            TodoChange::All(all) => *list = all,
            TodoChange::Add(new) => match list.iter_mut().find(|t| t.id == new.id) {
                Some(old) => *old = new,
                None => list.push(new),
            },
            TodoChange::Rename(id, title) => {
                if let Some(t) = list.iter_mut().find(|t| t.id == id) {
                    t.title = title;
                }
            }
            TodoChange::State(id, state) => {
                if let Some(t) = list.iter_mut().find(|t| t.id == id) {
                    t.state = state;
                }
            }
            TodoChange::Remove(id) => list.retain(|t| t.id != id),
        }
    }
}

/// Most bytes kept of what a tool was given or returned.
const MAX_DETAIL: usize = 32 * 1024;

/// What a tool was given or returned, fit to show and keep: without terminal colors, and with
/// the middle left out when it is very long (the end of a command's output matters most).
pub fn tool_text(text: &str) -> String {
    let text = without_escapes(text);
    let text = text.trim_end();
    if text.len() <= MAX_DETAIL {
        return text.to_string();
    }
    let mut head = MAX_DETAIL / 4;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - MAX_DETAIL * 3 / 4;
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    let left_out = text[head..tail].chars().count();
    format!(
        "{}\n\n… {left_out} characters left out …\n\n{}",
        &text[..head],
        &text[tail..]
    )
}

/// `text` without the escape sequences that color it in a terminal.
fn without_escapes(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('\u{1b}') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next_if_eq(&'[').is_some() {
            // Parameters, then one letter that ends it.
            while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
        }
    }
    out.into()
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
    /// What one step of the agent used. A reply is the sum of its steps.
    Spent(Tokens),
    /// How much each model the CLI used can hold, by the model's id.
    ContextWindows(Vec<(String, u64)>),
    TextDelta(String),
    /// More of what the model writes while it thinks, as far as the CLI shows it.
    Thinking(String),
    /// The agent changed its to-do list.
    Todo(TodoChange),
    Usage(Usage),
    /// The agent started using a tool (`summary` is e.g. a file path or command).
    ToolUse {
        id: String,
        name: String,
        summary: String,
        /// What it was given, whole (see `tool_text`): the command, or its arguments.
        input: String,
    },
    /// A tool finished. `change` is set when it modified a file.
    ToolResult {
        id: String,
        is_error: bool,
        change: Option<FileChange>,
        /// What it returned, as text (see `tool_text`). Pictures are left out.
        output: String,
    },
    /// The agent waits for the user's answer to this (`RunInput::answer`). Only with
    /// `RunRequest::ask`.
    Asks(Question),
    /// The question with this id needs no answer any more.
    AskEnded(String),
    /// The agent wants to open a program in the pane and waits for `RunInput::answer_pane`. That the
    /// user agreed is for the app to know: rules of the project may have allowed the call.
    OpensPane(crate::open_pane::PaneCall),
    /// The CLI took the servers of `RunInput::give_servers`, or says why not. `id`: of the call.
    ServersGiven {
        id: String,
        problem: Option<String>,
    },
    /// A line for the CLI, written at once. Never leaves this crate.
    Reply(String),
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

/// Tokens a model read and wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tokens {
    /// Read for the first time.
    pub fresh: u64,
    /// Read again from the vendor's cache, which costs far less.
    pub cached: u64,
    pub written: u64,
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
    /// Counts in `Mode::Edit` only.
    pub allow_edits: bool,
    /// Whether the turn may change anything at all.
    pub mode: crate::Mode,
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
    /// Let the agent keep a to-do list (`AgentEvent::Todo`). Claude only: newer CLIs leave
    /// their to-do tools out unless asked.
    pub todos: bool,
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
    /// What the agent is told about the pane and can open there during the turn. `None`: the chat has
    /// no pane. Only with `ask`.
    pub panes: Option<crate::open_pane::PaneOffer>,
    /// The server the agent works on, instead of this computer. Claude only, and `cwd` is then only
    /// where the CLI itself runs.
    pub server: Option<crate::server::ServerTools>,
    /// Claude options the chat was started with (see `options::parse`). Claude only.
    pub extra_args: Vec<String>,
    /// Image files the model should see with this prompt (see `images::is_image`). Claude
    /// gets them inline, Codex as `--image` arguments; Cursor ignores them.
    pub images: Vec<PathBuf>,
}

impl RunRequest {
    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        Self {
            config_dir: "/acc".into(),
            prompt: "hi".into(),
            resume: None,
            cwd: None,
            allow_edits: false,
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

    /// Whether files may be changed without asking.
    pub(crate) fn edits_freely(&self) -> bool {
        self.allow_edits && !self.mode.only_reads()
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_tool_text_keeps_its_start_and_its_end() {
        assert_eq!(tool_text("ok\n"), "ok");
        assert_eq!(tool_text("\u{1b}[1;32mgreen\u{1b}[0m x"), "green x");
        assert_eq!(tool_text("cut off\u{1b}["), "cut off");
        let long = format!("start{}end", "é".repeat(MAX_DETAIL));
        let kept = tool_text(&long);
        assert!(kept.starts_with("start") && kept.ends_with("end"));
        assert!(kept.contains("characters left out") && kept.len() < MAX_DETAIL + 100);
    }

    #[test]
    fn the_todo_list_follows_its_changes() {
        let todo = |id: &str, title: &str, state| Todo {
            id: id.into(),
            title: title.into(),
            state,
        };
        let mut list = Vec::new();
        for change in [
            TodoChange::State("1".into(), TodoState::Done),
            TodoChange::Add(todo("1", "a", TodoState::Open)),
            TodoChange::Add(todo("2", "b", TodoState::Open)),
            TodoChange::State("1".into(), TodoState::Done),
            TodoChange::Rename("2".into(), "c".into()),
        ] {
            change.apply(&mut list);
        }
        let want = [
            todo("1", "a", TodoState::Done),
            todo("2", "c", TodoState::Open),
        ];
        assert_eq!(list, want);
        TodoChange::Remove("1".into()).apply(&mut list);
        assert_eq!(list, want[1..]);
        TodoChange::All(Vec::new()).apply(&mut list);
        assert!(list.is_empty());
    }

    fn hunk(lines: &str) -> Hunk {
        Hunk {
            lines: lines.lines().map(str::to_string).collect(),
        }
    }

    fn joined(lines: Vec<&str>) -> String {
        lines.join("\n")
    }

    /// Every order of undoing the parts leads back to the old text.
    fn undone_in_any_order(h: &Hunk) {
        let (old, new) = (joined(h.old_lines()), joined(h.new_lines()));
        let parts = h.clone().split();
        for turn in 0..parts.len() {
            let mut text = new.clone();
            for k in 0..parts.len() {
                let part = &parts[(turn + k) % parts.len()];
                text = part.revert_in(&text).unwrap();
            }
            assert_eq!(text, old);
        }
    }

    // What Claude really made of "add discount and shout": one edit.
    const SHOP: &str = " \"\"\"Prices for a small shop.\"\"\"
 
+from decimal import ROUND_HALF_UP, Decimal
+
 
 def total(prices):
     \"\"\"The sum of all prices.\"\"\"
     return sum(prices)
+
+
+def discount(price, percent):
+    \"\"\"The price after taking `percent` off.\"\"\"
+    result = Decimal(str(price))
+
+    return float(result)
+
+
+def shout(name):
+    \"\"\"The name in capitals.\"\"\"
+    return name.upper()";

    #[test]
    fn an_edit_with_several_functions_is_split() {
        let h = hunk(SHOP);
        let parts = h.clone().split();
        assert_eq!(parts.len(), 3, "{parts:#?}");
        let has = |i: usize, what: &str| parts[i].lines.iter().any(|l| l.contains(what));
        assert!(has(0, "+from decimal") && !has(0, "+def"));
        assert!(has(1, "+def discount") && has(1, "+    return float") && !has(1, "shout"));
        assert!(has(2, "+def shout") && !has(2, "discount"));
        undone_in_any_order(&h);
    }

    #[test]
    fn a_change_inside_one_block_stays_whole() {
        for lines in [
            // Two places in one function, with a blank line between them.
            " fn a() {\n+    one();\n \n     two();\n+    three();\n }",
            // Replaced lines are not torn from what replaces them.
            " x\n \n-fn a() {}\n-\n-fn b() {}\n+fn a(i: u8) {}\n+\n+fn b(i: u8) {}\n \n y",
            "+fn only() {}",
            "-gone",
            "+",
        ] {
            let h = hunk(lines);
            assert_eq!(h.clone().split(), vec![h]);
        }
        assert_eq!(Hunk { lines: vec![] }.split().len(), 1);
    }

    #[test]
    fn methods_are_split_when_only_those_are_in_the_hunk() {
        let h = hunk(
            "         1\n     }\n \n+    fn b(&self) {\n+        2;\n+\n+        3;\n+    }\n+\n+    fn c(&self) {}\n+\n     fn d(&self) {}",
        );
        assert_eq!(h.clone().split().len(), 2);
        undone_in_any_order(&h);
    }
}
