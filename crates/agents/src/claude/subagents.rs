//! Subagents and background commands in the Claude CLI's output. Subagents'  messages carry `parent_tool_use_id` (the id of
//! the `Agent` call that started them) and `task_*` system events tell when they start and end,
//! which can be long after the main agent's reply. A subagent given more work (`SendMessage`)
//! starts again under the id of that call, while its messages keep the id of the `Agent` call,
//! so each is known here by its task id. Unlike the rest of the parser this needs memory
//! between lines.
use super::{parse_line, tool_summary};
use crate::event::{AgentEvent, FileChange};
use crate::open_pane::{self, PaneOffer};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// What an `Agent` call asked for.
#[derive(Default)]
struct Asked {
    title: String,
    kind: String,
    prompt: String,
}

#[derive(Default)]
pub(super) struct Tracker {
    /// By the id of the call. The entry stays, emptied, once the subagent has started.
    asked: HashMap<String, Asked>,
    /// The subagent each `Agent` or `SendMessage` call started, by the id of the call.
    by_call: HashMap<String, String>,
    /// Started and not ended.
    open: HashSet<String>,
    /// Ended. One that is stopped still sends a message or two after its end.
    ended: HashSet<String>,
    /// The CLI reports a subagent's edits without their diff, so it is made from the call.
    edits: HashMap<String, FileChange>,
    /// The CLI has begun on the prompt.
    begun: bool,
    /// What the agent can ask the server for the pane.
    offer: PaneOffer,
}

/// The result of a turn that only took note of a background task. A resumed session starts
/// with one when the previous run left a command running; the prompt comes after it.
fn only_noted_a_task(v: &Value) -> bool {
    v["type"] == "result"
        && v["origin"]["kind"] == "task-notification"
        && v["num_turns"] == 0
        && v["is_error"] != true
}

/// The main agent's shell commands in the background. A subagent's own ones end with it.
fn commands(v: &Value) -> Option<AgentEvent> {
    let own = |t: &&Value| t["task_type"] == "local_bash" && t["parent_task_id"].is_null();
    let name = |t: &Value| text(&t["description"]).unwrap_or_default();
    let tasks = v["tasks"].as_array()?;
    Some(AgentEvent::BackgroundCommands(
        tasks.iter().filter(own).map(name).collect(),
    ))
}

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.trim().is_empty()).map(Into::into)
}

impl Tracker {
    pub(super) fn new(offer: PaneOffer) -> Self {
        Self {
            offer,
            ..Self::default()
        }
    }

    /// The parser for a whole run: call it with each output line in order.
    pub(super) fn into_parser(mut self) -> impl FnMut(&str) -> Vec<AgentEvent> + Send {
        move |line| self.parse(line)
    }

    fn parse(&mut self, line: &str) -> Vec<AgentEvent> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return vec![];
        };
        if let Some(event) = open_pane::parse_request(&v, &self.offer) {
            return vec![event];
        }
        let kind = (v["type"].as_str(), v["subtype"].as_str());
        if let (Some("system"), Some("task_started" | "task_notification")) = kind {
            return self.task(&v).into_iter().collect();
        }
        if kind == (Some("system"), Some("background_tasks_changed")) {
            return commands(&v).into_iter().collect();
        }
        if !self.begun && only_noted_a_task(&v) {
            return vec![];
        }
        if matches!(kind.0, Some("assistant" | "user")) {
            self.begun = true;
            if let Some(id) = v["parent_tool_use_id"].as_str() {
                return self.step(id, &v);
            }
            self.note_calls(&v);
        }
        let mut out = parse_line(line);
        // The CLI's own commands (`/context`) are not echoed, only answered.
        if let Some(c) = v["local_command"]
            .as_str()
            .filter(|_| v["type"] == "result")
        {
            out.insert(0, AgentEvent::InputUsed(format!("/{c}")));
        }
        out.extend(self.answered(&v));
        out
    }

    /// Remembers what the main agent's `Agent` calls asked for.
    fn note_calls(&mut self, v: &Value) {
        for b in v["message"]["content"].as_array().into_iter().flatten() {
            if b["type"] != "tool_use" || !matches!(b["name"].as_str(), Some("Agent" | "Task")) {
                continue;
            }
            if let Some(id) = b["id"].as_str() {
                let of = |k: &str| text(&b["input"][k]).unwrap_or_default();
                let asked = Asked {
                    title: of("description"),
                    kind: of("subagent_type"),
                    prompt: of("prompt"),
                };
                self.asked.insert(id.to_string(), asked);
            }
        }
    }

    /// Subagent `id` starts on what `call` asked for.
    fn start(&mut self, id: &str, call: &str, v: &Value) -> AgentEvent {
        self.by_call.insert(call.to_string(), id.to_string());
        self.ended.remove(id);
        self.open.insert(id.to_string());
        let asked = self.asked.get_mut(call).map(std::mem::take);
        let asked = asked.unwrap_or_default();
        let or = |a: Option<String>, b: String| a.unwrap_or(b);
        AgentEvent::SubagentStarted {
            id: id.to_string(),
            title: or(
                text(&v["description"]).or_else(|| text(&v["task_description"])),
                asked.title,
            ),
            kind: or(text(&v["subagent_type"]), asked.kind),
            prompt: or(text(&v["prompt"]), asked.prompt),
            background: v["is_backgrounded"].as_bool().unwrap_or(false),
        }
    }

    /// `task_started` and `task_notification`. Other tasks (shell commands) are ignored.
    fn task(&mut self, v: &Value) -> Option<AgentEvent> {
        let call = v["tool_use_id"].as_str();
        let id = v["task_id"].as_str().or(call)?;
        if v["subtype"] == "task_started" {
            return (v["task_type"] == "local_agent")
                .then(|| self.start(id, call.unwrap_or(id), v));
        }
        self.end(id).then(|| AgentEvent::SubagentDone {
            id: id.to_string(),
            ok: v["status"] == "completed",
            report: text(&v["summary"]),
        })
    }

    /// True if subagent `id` was at work until now.
    fn end(&mut self, id: &str) -> bool {
        let was_open = self.open.remove(id);
        if was_open {
            self.ended.insert(id.to_string());
        }
        was_open
    }

    /// One message of the subagent that `call` started.
    fn step(&mut self, call: &str, v: &Value) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        // In a resumed session the call can be one of an earlier run.
        let known = self.by_call.get(call).map(String::as_str);
        let id = known.or(v["agent_id"].as_str()).unwrap_or(call).to_string();
        if self.ended.contains(&id) {
            return out;
        }
        // A CLI that does not announce its subagents: the first message does.
        if !self.open.contains(&id) {
            out.push(self.start(&id, call, v));
        }
        let own = v["type"] == "assistant";
        for b in v["message"]["content"].as_array().into_iter().flatten() {
            let ev = match b["type"].as_str() {
                Some("text") if own => text(&b["text"]).map(AgentEvent::TextDelta),
                Some("tool_use") => self.tool_use(b),
                Some("tool_result") => self.tool_result(b, v),
                _ => None,
            };
            out.extend(ev.map(|event| AgentEvent::Subagent {
                id: id.clone(),
                event: Box::new(event),
            }));
        }
        // It may start subagents itself.
        self.note_calls(v);
        out
    }

    fn tool_use(&mut self, b: &Value) -> Option<AgentEvent> {
        let (id, name) = (b["id"].as_str()?, b["name"].as_str()?);
        if let Some(c) = edit_from_call(name, &b["input"]) {
            self.edits.insert(id.to_string(), c);
        }
        Some(AgentEvent::ToolUse {
            id: id.to_string(),
            name: name.to_string(),
            summary: tool_summary(name, &b["input"]),
            input: super::details::input(name, &b["input"]),
        })
    }

    fn tool_result(&mut self, b: &Value, v: &Value) -> Option<AgentEvent> {
        let id = b["tool_use_id"].as_str()?;
        let is_error = b["is_error"].as_bool().unwrap_or(false);
        let from_call = self.edits.remove(id).filter(|_| !is_error);
        Some(AgentEvent::ToolResult {
            id: id.to_string(),
            is_error,
            change: super::file_change(&v["tool_use_result"]).or(from_call),
            output: super::details::output(&b["content"]),
        })
    }

    /// The `Agent` call of a subagent that is still open got its answer: it ended, unless the
    /// answer only says that it was launched in the background.
    fn answered(&mut self, v: &Value) -> Vec<AgentEvent> {
        let r = &v["tool_use_result"];
        if v["type"] != "user" || r["isAsync"] == true || r["status"] == "async_launched" {
            return vec![];
        }
        let blocks = v["message"]["content"].as_array().into_iter().flatten();
        blocks
            .filter(|b| b["type"] == "tool_result")
            .filter_map(|b| {
                let call = b["tool_use_id"].as_str()?;
                // The answer to a `SendMessage` only says that it was delivered.
                if !self.asked.contains_key(call) {
                    return None;
                }
                let id = self.by_call.get(call)?.clone();
                self.end(&id).then(|| AgentEvent::SubagentDone {
                    id,
                    ok: b["is_error"] != true,
                    report: r["content"][0]["text"]
                        .as_str()
                        .and_then(|t| text(&t.into())),
                })
            })
            .collect()
    }
}

/// The change an `Edit`, `MultiEdit` or `Write` call asks for. The call does not say what the
/// file held before, so the change can be shown but not undone from it.
fn edit_from_call(name: &str, input: &Value) -> Option<FileChange> {
    let path = input["file_path"].as_str()?;
    let mut diff = Vec::new();
    let mut add = |mark: char, v: &Value| {
        let lines = v.as_str().unwrap_or("").lines();
        diff.extend(lines.map(|l| format!("{mark}{l}")));
    };
    match name {
        "Edit" => {
            add('-', &input["old_string"]);
            add('+', &input["new_string"]);
        }
        "MultiEdit" => {
            for e in input["edits"].as_array().into_iter().flatten() {
                add('-', &e["old_string"]);
                add('+', &e["new_string"]);
            }
        }
        "Write" => add('+', &input["content"]),
        _ => return None,
    }
    Some(FileChange {
        path: path.into(),
        original: None,
        created: false,
        diff,
        hunks: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(raw: &str) -> Vec<AgentEvent> {
        let mut parse = Tracker::default().into_parser();
        raw.lines().flat_map(&mut parse).collect()
    }

    /// Title, tools, texts and final report per subagent.
    type Story = (String, Vec<String>, Vec<String>, Option<String>);

    fn story(evs: &[AgentEvent]) -> Vec<Story> {
        let mut out = Vec::new();
        for e in evs {
            let AgentEvent::SubagentStarted { id, title, .. } = e else {
                continue;
            };
            let (mut tools, mut texts, mut done) = (vec![], vec![], None);
            for e in evs {
                match e {
                    AgentEvent::Subagent { id: i, event } if i == id => match &**event {
                        AgentEvent::ToolUse { summary, .. } => tools.push(summary.clone()),
                        AgentEvent::TextDelta(t) => texts.push(t.clone()),
                        _ => {}
                    },
                    AgentEvent::SubagentDone { id: i, ok, report } if i == id => {
                        assert!(ok);
                        assert!(done.is_none(), "ends once");
                        done = Some(report.clone().unwrap());
                    }
                    _ => {}
                }
            }
            out.push((title.clone(), tools, texts, done));
        }
        out
    }

    #[test]
    fn background_subagents_are_told_apart() {
        let evs = events(include_str!(
            "../../tests/fixtures/claude_subagents_background.jsonl"
        ));
        let s = story(&evs);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].0, "Read a.txt after sleep");
        assert_eq!(s[0].1, ["Bash sleep 8", "Read /work/a.txt"]);
        assert_eq!(s[0].2, ["apple"]);
        assert_eq!(s[1].0, "Read b.txt word");
        assert_eq!(s[1].3.as_deref(), Some("pear"));
        // Their tools are not the main agent's: that one only started them.
        let main: Vec<_> = evs
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolUse { summary, .. } => Some(summary.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            main,
            ["Agent Read a.txt after sleep", "Agent Read b.txt word"]
        );
        // Being launched is not the end: the first reply is over before either reports.
        let at = |f: fn(&AgentEvent) -> bool| evs.iter().position(f).unwrap();
        let first_reply = at(|e| matches!(e, AgentEvent::Done { .. }));
        assert!(first_reply < at(|e| matches!(e, AgentEvent::SubagentDone { .. })));
    }

    /// Starts, ends and (once each) steps, as `+`, `-` and `.` with the number of the subagent.
    fn course(raw: &str) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        let mut out: Vec<String> = Vec::new();
        for e in events(raw) {
            let (mark, id) = match e {
                AgentEvent::SubagentStarted { id, .. } => ('+', id),
                AgentEvent::Subagent { id, .. } => ('.', id),
                AgentEvent::SubagentDone { id, .. } => ('-', id),
                _ => continue,
            };
            let n = ids.iter().position(|i| *i == id).unwrap_or_else(|| {
                ids.push(id);
                ids.len() - 1
            });
            let step = format!("{mark}{n}");
            if out.last() != Some(&step) {
                out.push(step);
            }
        }
        out
    }

    #[test]
    fn a_subagent_given_more_work_is_still_the_same_one() {
        let raw = include_str!("../../tests/fixtures/claude_subagent_continued.jsonl");
        assert_eq!(course(raw), ["+0", ".0", "-0", "+0", ".0", "-0"]);
        let prompts: Vec<_> = events(raw)
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::SubagentStarted { prompt, .. } => Some(prompt),
                _ => None,
            })
            .collect();
        assert!(prompts[0].starts_with("Read the file a.txt"));
        assert!(prompts[1].starts_with("Run `sleep 12`"));
        // Also when the run that started it is over.
        let raw = include_str!("../../tests/fixtures/claude_subagent_continued_after_resume.jsonl");
        assert_eq!(course(raw), ["+0", ".0", "-0"]);
    }

    #[test]
    fn a_stopped_subagent_does_not_start_again() {
        let raw = include_str!("../../tests/fixtures/claude_subagent_stopped.jsonl");
        assert_eq!(course(raw), ["+0", ".0", "-0"]);
    }

    #[test]
    fn a_leftover_background_command_does_not_end_the_turn() {
        for raw in [
            include_str!("../../tests/fixtures/claude_resume_leftover_task.jsonl"),
            // A subagent and two commands: more than one such turn.
            include_str!("../../tests/fixtures/claude_resume_leftover_subagent.jsonl"),
        ] {
            let done: Vec<_> = events(raw)
                .into_iter()
                .filter_map(|e| match e {
                    AgentEvent::Done { text, .. } => Some(text),
                    _ => None,
                })
                .collect();
            assert_eq!(done, ["5"], "only the answer to the prompt ends the turn");
        }
    }

    #[test]
    fn background_commands_are_listed_while_they_run() {
        let evs = events(include_str!(
            "../../tests/fixtures/claude_background_commands.jsonl"
        ));
        let course: Vec<String> = evs
            .iter()
            .filter_map(|e| match e {
                AgentEvent::BackgroundCommands(c) => Some(c.join(", ")),
                AgentEvent::Done { .. } => Some("done".into()),
                _ => None,
            })
            .collect();
        let (a, b) = (
            "Sleep 6 seconds then echo a",
            "Sleep 15 seconds then echo b",
        );
        let both = format!("{a}, {b}");
        // Two replies while both run, then one for each that ends.
        assert_eq!(course, [a, &both, "done", "done", b, "done", "", "done"]);
    }

    #[test]
    fn a_subagents_own_command_is_not_waited_for() {
        let evs = events(
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b","task_type":"local_bash","description":"x","parent_task_id":"a"}]}"#,
        );
        assert_eq!(evs, [AgentEvent::BackgroundCommands(vec![])]);
    }

    #[test]
    fn a_command_answered_without_a_turn_still_ends() {
        let evs = events(
            r###"{"type":"result","subtype":"success","is_error":false,"num_turns":0,"result":"## Context Usage","local_command":"context"}"###,
        );
        assert!(matches!(
            &evs[..],
            [AgentEvent::InputUsed(c), AgentEvent::Done { .. }] if c == "/context"
        ));
    }

    #[test]
    fn foreground_subagents_report_their_edits() {
        let evs = events(include_str!(
            "../../tests/fixtures/claude_subagents_foreground.jsonl"
        ));
        assert_eq!(story(&evs).len(), 2);
        let changes: Vec<_> = evs
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Subagent { event, .. } => match &**event {
                    AgentEvent::ToolResult {
                        change: Some(c), ..
                    } => Some((c.path.to_string_lossy().into_owned(), c.diff.clone())),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(
            changes,
            [
                (
                    "/work/a.txt".into(),
                    vec!["-apple".to_string(), "+APPLE".into()]
                ),
                ("/work/c.txt".into(), vec!["+cherry".to_string()])
            ]
        );
    }

    #[test]
    fn works_without_task_events() {
        // An older CLI: no `task_started` / `task_notification`.
        let evs = events(concat!(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Task","input":{"description":"Look","prompt":"Look around"}}]}}"#,
            "\n",
            r#"{"type":"assistant","parent_tool_use_id":"t1","message":{"content":[{"type":"tool_use","id":"t2","name":"Read","input":{"file_path":"/x"}}]}}"#,
            "\n",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]},"tool_use_result":{"status":"completed","content":[{"type":"text","text":"All good"}]}}"#,
            "\n",
        ));
        let s = story(&evs);
        assert_eq!(
            s,
            [(
                "Look".into(),
                vec!["Read /x".to_string()],
                vec![],
                Some("All good".into())
            )]
        );
    }
}
