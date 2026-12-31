//! What the agent asked to do but was not allowed to, and the rules that keep removals
//! behind an explicit question.
//!
//! Usually the CLI asks the app while it works (`Question`) and waits for the user's answer.
//! Without that (an older CLI, the on-screen assistant, a chat with settings of its own) it
//! denies what is not allowed and reports the denials when the turn ends; the app then asks
//! the user and resumes the session with the answer. Anything that removes files is always
//! asked about or denied (see `removal_rules`), even with "allow everything".
use crate::open_pane::{self, NewPane, PaneWish};
use serde_json::{json, Value};

/// Told to the agent in a turn in which it cannot ask, so that it stops at a refusal and leaves the
/// decision to the user.
pub const DENIAL_GUIDANCE: &str = "When a tool call or command is refused for lack of permission, stop there: call no more tools, do not try to reach the same goal another way, and say in one sentence what you need to be allowed to do. The user is asked about it as soon as you stop, and you go on from there once they allow it. Use the edit and read tools for files rather than shell commands, as those need permission more often. Deleting files is always refused until the user allows it, and a longer command that also deletes something is refused as a whole: leave deletions out of other commands, and do them last, in a command of their own.";

/// The same for a turn in which the user is asked right away.
pub const ASKING_GUIDANCE: &str = "When a tool call needs permission, the user is asked while you wait, and the call goes on or is refused by their answer. If they say no, do not do the same thing another way: carry on without it, or stop and say in one sentence why you need it. If a call is refused without the user having been asked, do not work around it either: stop and say in one sentence what you need to be allowed to do. Deleting files always asks the user: leave deletions out of other commands, and do them last, in a command of their own.";

/// Tools that need no question when the user lets the agent run everything. A shell command can
/// read and write files anywhere, so the file tools may too; without them the CLI refuses every
/// file outside the project. Changing files still needs `edits`.
pub fn free_tools(edits: bool) -> Vec<String> {
    let mut tools = vec!["Bash", "PowerShell", "WebFetch", "WebSearch", "Read"];
    if edits {
        tools.extend(EDIT_TOOLS);
    }
    tools.into_iter().map(str::to_owned).collect()
}

/// The same in a mode that only reads (`Mode::only_reads`). A command is asked about then, unless
/// the CLI itself knows that it only reads.
pub fn reading_tools() -> Vec<String> {
    ["WebFetch", "WebSearch", "Read"].map(str::to_owned).into()
}

/// Whether a permission rule, like `WebFetch(domain:x.org)`, is about a tool that only reads.
pub fn is_reading_rule(rule: &str) -> bool {
    only_reads(rule.split('(').next().unwrap_or_default().trim())
}

/// Whether a tool (as in `AgentEvent::ToolUse`) only reads, so that no file can have changed
/// because of it. Tools not known here may change anything.
pub fn only_reads(tool: &str) -> bool {
    matches!(
        tool,
        "Read"
            | "Glob"
            | "Grep"
            | "LS"
            | "Ls"
            | "WebFetch"
            | "WebSearch"
            | "TodoWrite"
            | "TaskCreate"
            | "TaskUpdate"
            | "TaskList"
            | "TaskGet"
    )
}

pub(crate) const EDIT_TOOLS: [&str; 3] = ["Edit", "Write", "NotebookEdit"];

/// Claude's tool for asking the user to choose.
pub(crate) const ASK_TOOL: &str = "AskUserQuestion";

/// One tool call the CLI refused.
#[derive(Debug, Clone, PartialEq)]
pub struct Denial {
    pub tool: String,
    /// The command, URL or path the call was about (empty if unknown).
    pub detail: String,
    /// The refused call's id, matching `AgentEvent::ToolUse::id` (empty if unknown).
    pub tool_use_id: String,
}

impl Denial {
    /// A shell command (not a file edit or a web request).
    pub fn is_shell(&self) -> bool {
        is_shell_tool(&self.tool)
    }

    /// A change to a file with one of the edit tools.
    pub fn is_edit(&self) -> bool {
        EDIT_TOOLS.contains(&self.tool.as_str())
    }

    /// The same call as `other`, made again.
    pub fn repeats(&self, other: &Denial) -> bool {
        self.tool == other.tool && self.detail == other.detail
    }

    /// Rule to remember when the user allows everything and `free_tools` does not cover this
    /// call: the tool, or the whole MCP server it belongs to.
    pub fn everything_rule(&self) -> Option<String> {
        if self.tool.is_empty() || free_tools(true).contains(&self.tool) {
            return None;
        }
        let server = self
            .tool
            .strip_prefix("mcp__")
            .and_then(|t| t.split_once("__"))
            .map(|(server, _)| format!("mcp__{server}"));
        Some(server.unwrap_or_else(|| self.tool.clone()))
    }

    /// Whether this call deletes something (shell commands only).
    pub fn is_removal(&self) -> bool {
        self.is_shell() && is_removal(&self.detail)
    }

    /// Rule that allows exactly this call for one turn.
    pub fn once_rule(&self) -> String {
        if self.is_shell() && !self.detail.is_empty() && !self.detail.contains(['(', ')', '\n']) {
            format!("{}({})", self.tool, self.detail.trim())
        } else {
            self.tool.clone()
        }
    }

    /// Rule that allows this kind of command from now on, e.g. `Bash(git status:*)`.
    /// `None` when that would be too broad or unclear: chained commands, removals, and
    /// anything that is not a plain shell command.
    pub fn lasting_rule(&self) -> Option<String> {
        if !self.is_shell() {
            return (!self.tool.is_empty()).then(|| self.tool.clone());
        }
        if self.is_removal() {
            return None;
        }
        let prefix = command_prefix(&self.detail)?;
        Some(format!("{}({prefix}:*)", self.tool))
    }

    /// Rules that allow this kind of command from now on, one per part of a chained
    /// command (`cd app && npm test` -> `Bash(cd:*)`, `Bash(npm test:*)`), as the CLI checks
    /// each part on its own. Empty when any part is too broad or unclear (see `lasting_rule`).
    pub fn lasting_rules(&self) -> Vec<String> {
        if !self.is_shell() {
            return self.lasting_rule().into_iter().collect();
        }
        if self.is_removal() {
            return Vec::new();
        }
        let mut rules = Vec::new();
        for part in split_chain(&self.detail) {
            let Some(prefix) = command_prefix(&part) else {
                return Vec::new();
            };
            let rule = format!("{}({prefix}:*)", self.tool);
            if !rules.contains(&rule) {
                rules.push(rule);
            }
        }
        rules
    }
}

/// The parts of a command chained with `&&`, `||`, `;` or `|`, with a trailing `2>&1`
/// dropped. Quoted text is not understood: a part that still holds an operator is later
/// refused by `command_prefix`.
pub(crate) fn split_chain(command: &str) -> Vec<String> {
    let mut parts = vec![command.replace("2>&1", " ")];
    for sep in ["&&", "||", ";", "|"] {
        parts = parts
            .iter()
            .flat_map(|p| p.split(sep).map(str::to_owned).collect::<Vec<_>>())
            .collect();
    }
    parts
        .into_iter()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect()
}

fn is_shell_tool(tool: &str) -> bool {
    matches!(tool, "Bash" | "PowerShell")
}

/// The words a rule should match: the program, plus its subcommand for tools that have them.
fn command_prefix(command: &str) -> Option<String> {
    let c = command.trim();
    if c.is_empty() || c.contains(['\n', ';', '&', '|', '<', '>', '`', '$', '(', ')', '*']) {
        return None;
    }
    let mut words = c.split_whitespace();
    let program = words.next()?;
    if program.starts_with('-') || program.contains(['"', '\'']) {
        return None;
    }
    // Programs that run another command (or code) given as their arguments: a rule for them
    // would allow anything, including removals hidden inside quotes (`bash -c 'rm …'`).
    const WRAPPERS: &[&str] = &[
        "sudo",
        "doas",
        "su",
        "env",
        "xargs",
        "eval",
        "exec",
        "command",
        "builtin",
        "nohup",
        "nice",
        "ionice",
        "timeout",
        "time",
        "watch",
        "stdbuf",
        "chroot",
        "setsid",
        "flock",
        "strace",
        "bash",
        "sh",
        "zsh",
        "fish",
        "dash",
        "ksh",
        "csh",
        "tcsh",
        "pwsh",
        "powershell",
        "cmd",
        "npx",
        "pnpx",
        "bunx",
        "uvx",
        "pipx",
        "python",
        "python3",
        "node",
        "deno",
        "bun",
        "perl",
        "ruby",
        "php",
        "lua",
        "osascript",
        "ssh",
        "busybox",
        "find",
        "awk",
        "gawk",
        "parallel",
        "script",
    ];
    let base = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_lowercase();
    let base = base.trim_end_matches(".exe");
    if WRAPPERS.contains(&base) || base.starts_with("python") {
        return None;
    }
    const SUBCOMMAND_TOOLS: &[&str] = &[
        "git",
        "cargo",
        "npm",
        "pnpm",
        "yarn",
        "docker",
        "kubectl",
        "go",
        "dotnet",
        "pip",
        "gh",
        "rustup",
        "bun",
        "deno",
        "composer",
        "bundle",
        "gradle",
        "mvn",
        "terraform",
    ];
    if SUBCOMMAND_TOOLS.contains(&program) {
        if let Some(sub) = words.next().filter(|w| {
            w.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !w.starts_with('-')
        }) {
            return Some(format!("{program} {sub}"));
        }
    }
    Some(program.to_string())
}

/// Whether a shell command removes files or folders (or can). Errs on the side of asking.
pub fn is_removal(command: &str) -> bool {
    const WORDS: &[&str] = &[
        "rm",
        "rmdir",
        "unlink",
        "shred",
        "del",
        "erase",
        "rd",
        "ri",
        "remove-item",
        "trash",
        "trash-put",
        "gio",
    ];
    let words: Vec<String> = command
        .split(|c: char| c.is_whitespace() || ";&|()`<>".contains(c))
        .map(|w| w.trim_matches(['"', '\'']).to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let base = |w: &str| {
        w.rsplit(['/', '\\'])
            .next()
            .unwrap_or(w)
            .trim_end_matches(".exe")
            .to_string()
    };
    words.iter().enumerate().any(|(i, w)| {
        let b = base(w);
        WORDS.contains(&b.as_str())
            || w == "-delete"
            || w.contains("[io.file]::delete")
            || w.contains("[io.directory]::delete")
            || (b == "git" && git_subcommand(&words[i + 1..]).is_some_and(|n| n == "clean"))
    })
}

/// The subcommand after `git`, past options like `-C <folder>` that come before it.
fn git_subcommand(words: &[String]) -> Option<&str> {
    let mut rest = words.iter();
    while let Some(w) = rest.next() {
        // `-C` and `-c` (the words are in lower case) have a value.
        if w == "-c" {
            rest.next();
        } else if !w.starts_with('-') {
            return Some(w);
        }
    }
    None
}

/// Whether an allow rule such as `Bash(rm:*)` would permit removals.
pub fn is_removal_rule(rule: &str) -> bool {
    let Some((tool, inner)) = rule.split_once('(') else {
        return false;
    };
    is_shell_tool(tool)
        && is_removal(
            inner
                .trim_end_matches(')')
                .trim_end_matches(":*")
                .trim_end_matches('*'),
        )
}

/// Deny rules passed to the CLI so removals are never silently allowed.
pub fn removal_rules() -> Vec<String> {
    removal_rules_except(&[])
}

/// `removal_rules` without the rules that would block the removals the user just approved,
/// so only that kind of removal (e.g. `rm`) goes through; other kinds stay blocked.
pub fn removal_rules_except(approved: &[String]) -> Vec<String> {
    let approved: Vec<String> = approved.iter().map(|c| c.to_lowercase()).collect();
    let blocks_approved = |pattern: &str| {
        let pattern = pattern.trim_end_matches(":*").to_lowercase();
        let parts: Vec<&str> = pattern
            .split('*')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        approved
            .iter()
            .any(|c| parts.iter().all(|p| contains_words(c, p)))
    };
    removal_rule_patterns()
        .into_iter()
        .filter(|(_, p)| !blocks_approved(p))
        .map(|(tool, p)| format!("{tool}({p})"))
        .collect()
}

/// Whether `words` (one or more words, or `-delete`) appears in `command` as whole words.
fn contains_words(command: &str, words: &str) -> bool {
    let tokens: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || ";&|()`<>\"'".contains(c))
        .filter(|w| !w.is_empty())
        .map(|w| w.rsplit(['/', '\\']).next().unwrap_or(w))
        .map(|w| w.strip_suffix(".exe").unwrap_or(w))
        .collect();
    let want: Vec<&str> = words.split_whitespace().collect();
    !want.is_empty() && tokens.windows(want.len()).any(|w| w == want.as_slice())
}

fn removal_rule_patterns() -> Vec<(&'static str, &'static str)> {
    let mut rules = Vec::new();
    for tool in ["Bash", "PowerShell"] {
        for p in [
            "rm:*",
            "* rm *",
            "* rm",
            "rmdir:*",
            "* rmdir *",
            "unlink:*",
            "shred:*",
            "del:*",
            "erase:*",
            "rd:*",
            "Remove-Item:*",
            "* Remove-Item *",
            "ri:*",
            "* -delete",
            "* -delete *",
            "git clean:*",
            "git -C * clean",
            "git -C * clean *",
            "git rm:*",
            "trash:*",
            "trash-put:*",
        ] {
            rules.push((tool, p));
        }
    }
    rules
}

/// A call that waits for the user's answer during a turn. Answer it with `RunInput::answer`.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// The CLI's id for the question.
    pub id: String,
    pub call: Denial,
    /// One of the files the CLI always asks about (`.git`, `.claude`): a lasting rule does not
    /// stop it asking.
    pub protected: bool,
    /// What the user has to choose, when the agent asks that instead of permission (never empty
    /// then; answered with `Answer::Choices`).
    pub choices: Vec<Choice>,
    /// What the tool was called with, which an answer has to give back.
    pub(crate) input: Value,
}

impl Question {
    /// What the agent wants to have in the pane, if that is the question.
    pub fn pane(&self) -> Option<PaneWish> {
        match self.call.tool.as_str() {
            open_pane::TOOL => Some(PaneWish::open(&self.input)),
            open_pane::CREATE_TOOL => Some(PaneWish::Create(NewPane::read(&self.input))),
            _ => None,
        }
    }
}

/// A question with options the agent asks (its `AskUserQuestion` tool).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choice {
    pub question: String,
    /// A word or two about the subject (can be empty).
    pub header: String,
    /// More than one option can be picked.
    pub multi: bool,
    pub options: Vec<ChoiceOption>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChoiceOption {
    pub label: String,
    pub description: String,
    /// Text that shows what the option looks like, such as a sketch or code (can be empty).
    pub preview: String,
}

/// The questions in the input of an `AskUserQuestion` call.
fn parse_choices(input: &Value) -> Vec<Choice> {
    let text = |v: &Value| v.as_str().unwrap_or_default().trim().to_owned();
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    list(&input["questions"])
        .iter()
        .map(|q| Choice {
            // Exactly as asked: the answer refers to it.
            question: q["question"].as_str().unwrap_or_default().to_owned(),
            header: text(&q["header"]),
            multi: q["multiSelect"] == true,
            options: list(&q["options"])
                .iter()
                .map(|o| ChoiceOption {
                    label: text(&o["label"]),
                    description: text(&o["description"]),
                    preview: o["preview"]
                        .as_str()
                        .unwrap_or_default()
                        .trim_end()
                        .to_owned(),
                })
                .filter(|o| !o.label.is_empty())
                .collect(),
        })
        .filter(|c| !c.question.is_empty())
        .collect()
}

/// The user's answer to a `Question`.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// Do it. `rules` are allowed without asking for the rest of the run.
    Allow {
        rules: Vec<String>,
    },
    Deny,
    /// For each of the question's `choices`, the labels picked and what the user wrote.
    Choices(Vec<Vec<String>>),
}

/// The question in a `control_request` line, if it is one.
pub(crate) fn parse_question(v: &Value) -> Option<Question> {
    let r = &v["request"];
    if r["subtype"] != "can_use_tool" {
        return None;
    }
    let mut call = parse_call(r, &r["input"])?;
    if call.detail.is_empty() {
        call.detail = r["description"].as_str().unwrap_or("").to_owned();
    }
    let choices = if call.tool == ASK_TOOL {
        parse_choices(&r["input"])
    } else {
        Vec::new()
    };
    Some(Question {
        choices,
        id: v["request_id"].as_str()?.to_owned(),
        call,
        protected: r["decision_reason_type"] == "safetyCheck",
        input: r["input"].clone(),
    })
}

/// The stdin line that answers `q`.
pub(crate) fn answer_line(q: &Question, answer: &Answer) -> String {
    let response = match answer {
        Answer::Deny if !q.choices.is_empty() => json!({
            "behavior": "deny",
            "message": "The user skipped the question. Decide yourself and say what you chose.",
        }),
        Answer::Choices(answers) => {
            let mut input = q.input.clone();
            input["answers"] = q
                .choices
                .iter()
                .zip(answers)
                .map(|(c, a)| {
                    // Several as a list: the CLI would take them for free text in one string.
                    let answer = if c.multi {
                        json!(a)
                    } else {
                        json!(a.join(", "))
                    };
                    (c.question.clone(), answer)
                })
                .collect::<serde_json::Map<_, _>>()
                .into();
            json!({ "behavior": "allow", "updatedInput": input })
        }
        Answer::Deny => json!({
            "behavior": "deny",
            "message": "The user said no to this. Do not do it another way.",
        }),
        Answer::Allow { rules } => {
            let mut r = json!({ "behavior": "allow", "updatedInput": q.input });
            if !rules.is_empty() {
                let rules: Vec<Value> = rules.iter().map(|r| rule_parts(r)).collect();
                r["updatedPermissions"] = json!([{
                    "type": "addRules",
                    "behavior": "allow",
                    "destination": "session",
                    "rules": rules,
                }]);
            }
            r
        }
    };
    let line = json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": q.id, "response": response },
    });
    format!("{line}\n")
}

/// `Bash(npm test:*)` as the CLI wants it in an answer: the tool and what is in the brackets.
fn rule_parts(rule: &str) -> Value {
    match rule.split_once('(') {
        Some((tool, rest)) => {
            let content = rest.strip_suffix(')').unwrap_or(rest);
            json!({ "toolName": tool, "ruleContent": content })
        }
        None => json!({ "toolName": rule }),
    }
}

fn parse_call(v: &Value, input: &Value) -> Option<Denial> {
    let detail = [
        "command",
        "url",
        "file_path",
        "notebook_path",
        "path",
        "query",
    ]
    .iter()
    .find_map(|k| input[*k].as_str())
    .unwrap_or("");
    Some(Denial {
        tool: v["tool_name"].as_str()?.to_owned(),
        detail: detail.to_owned(),
        tool_use_id: v["tool_use_id"].as_str().unwrap_or("").to_owned(),
    })
}

/// The denials listed in a `result` line of the CLI's stream.
pub(crate) fn parse_denials(result: &Value) -> Vec<Denial> {
    result["permission_denials"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| parse_call(d, &d["tool_input"]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bash(c: &str) -> Denial {
        Denial {
            tool: "Bash".into(),
            detail: c.into(),
            tool_use_id: String::new(),
        }
    }

    #[test]
    fn only_rules_for_reading_count_in_a_reading_mode() {
        assert!(reading_tools().iter().all(|r| is_reading_rule(r)));
        assert!(is_reading_rule("WebFetch(domain:docs.rs)"));
        for rule in ["Bash", "Bash(cargo test:*)", "Edit", "mcp__x__y", ""] {
            assert!(!is_reading_rule(rule), "{rule}");
        }
    }

    #[test]
    fn a_question_is_answered_with_its_own_input() {
        let line: Value = serde_json::from_str(
            r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm a","description":"x"},"decision_reason_type":"rule","tool_use_id":"t1"}}"#,
        )
        .unwrap();
        let q = parse_question(&line).unwrap();
        assert!(q.call.is_removal() && !q.protected);
        assert_eq!(q.call.tool_use_id, "t1");

        let rules = vec!["Bash(npm test:*)".into(), "mcp__unreal".into()];
        let yes = answer_line(&q, &Answer::Allow { rules });
        assert!(yes.ends_with('\n') && yes.trim_end().lines().count() == 1);
        let v: Value = serde_json::from_str(&yes).unwrap();
        assert_eq!(v["response"]["request_id"], "r1");
        let r = &v["response"]["response"];
        assert_eq!(r["updatedInput"]["command"], "rm a");
        assert_eq!(
            r["updatedPermissions"][0]["rules"],
            json!([{"toolName": "Bash", "ruleContent": "npm test:*"}, {"toolName": "mcp__unreal"}])
        );
        let no: Value = serde_json::from_str(&answer_line(&q, &Answer::Deny)).unwrap();
        assert_eq!(no["response"]["response"]["behavior"], "deny");

        let other = json!({"request_id": "r2", "request": {"subtype": "hook_callback"}});
        assert_eq!(parse_question(&other), None);
    }

    #[test]
    fn a_question_with_options_is_answered_by_its_text() {
        // Shape recorded from claude 2.1.357.
        let line: Value = serde_json::from_str(
            r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","display_name":"AskUserQuestion","input":{"questions":[{"question":"Red or blue?","header":"Color","options":[{"label":"Red","description":"r","preview":"RED"},{"label":"Blue","description":"b"}],"multiSelect":false},{"question":"Which parts?","header":"Parts","options":[{"label":"A, big","description":"r"},{"label":"B","description":"b"}],"multiSelect":true}]},"tool_use_id":"toolu_0","requires_user_interaction":true}}"#,
        )
        .unwrap();
        let q = parse_question(&line).unwrap();
        assert_eq!(q.choices.len(), 2);
        assert!(!q.choices[0].multi && q.choices[1].multi);
        assert_eq!(q.choices[0].options[0].preview, "RED");
        assert_eq!(q.choices[1].options[0].label, "A, big");

        let picked = vec![vec!["Blue".into()], vec!["A, big".into(), "B".into()]];
        let v: Value = serde_json::from_str(&answer_line(&q, &Answer::Choices(picked))).unwrap();
        let input = &v["response"]["response"]["updatedInput"];
        assert_eq!(
            input["answers"],
            json!({"Red or blue?": "Blue", "Which parts?": ["A, big", "B"]})
        );
        assert_eq!(input["questions"], line["request"]["input"]["questions"]);

        let skipped: Value = serde_json::from_str(&answer_line(&q, &Answer::Deny)).unwrap();
        let r = &skipped["response"]["response"];
        assert_eq!(r["behavior"], "deny");
        assert!(r["message"].as_str().unwrap().contains("skipped"));
    }

    #[test]
    fn odd_questions_do_not_break_the_parser() {
        for input in [
            json!({}),
            json!({"questions": "x"}),
            json!({"questions": [1, {}]}),
        ] {
            assert!(parse_choices(&input).is_empty(), "{input}");
        }
        let bare = parse_choices(&json!({"questions": [{"question": "Why?"}]}));
        assert!(bare[0].options.is_empty(), "can still be answered in words");
    }

    #[test]
    fn spots_removals() {
        for c in [
            "rm a.txt",
            "rm -rf build",
            "cd x && rm y",
            "/bin/rm a",
            "find . -name '*.o' -delete",
            "git clean -fd",
            "git rm a",
            "Remove-Item -Recurse foo",
            "del foo.txt",
            "sudo rm -r /tmp/x",
            "ls | xargs rm",
            "git -C app clean -fd",
            "git -c a.b=c --no-pager clean -f",
            "git -C app rm a",
        ] {
            assert!(is_removal(c), "{c}");
        }
        for c in [
            "ls -la",
            "cargo build",
            "git status",
            "terraform plan",
            "echo hi",
            "git -C clean status",
            "git commit -m 'make clean work'",
        ] {
            assert!(!is_removal(c), "{c}");
        }
    }

    #[test]
    fn removal_rules_are_recognised_and_never_lasting() {
        assert!(is_removal_rule("Bash(rm:*)"));
        assert!(is_removal_rule("PowerShell(Remove-Item:*)"));
        assert!(!is_removal_rule("Bash(git status:*)"));
        assert!(!is_removal_rule("WebFetch"));
        assert_eq!(bash("rm a").lasting_rule(), None);
        assert!(bash("rm a").is_removal());
    }

    #[test]
    fn lasting_rules_are_narrow() {
        assert_eq!(
            bash("git status -s").lasting_rule().as_deref(),
            Some("Bash(git status:*)")
        );
        assert_eq!(
            bash("make test").lasting_rule().as_deref(),
            Some("Bash(make:*)")
        );
        assert_eq!(
            bash("cargo build --release").lasting_rule().as_deref(),
            Some("Bash(cargo build:*)")
        );
        assert_eq!(bash("ls && curl x").lasting_rule(), None);
        assert_eq!(bash("echo $(whoami)").lasting_rule(), None);
        let web = Denial {
            tool: "WebFetch".into(),
            detail: "https://x.y".into(),
            tool_use_id: String::new(),
        };
        assert_eq!(web.lasting_rule().as_deref(), Some("WebFetch"));
    }

    #[test]
    fn lasting_rules_cover_each_part_of_a_chain() {
        assert_eq!(
            bash("cd app && npm test 2>&1 | tail -20").lasting_rules(),
            ["Bash(cd:*)", "Bash(npm test:*)", "Bash(tail:*)"]
        );
        assert_eq!(bash("git status").lasting_rules(), ["Bash(git status:*)"]);
        assert!(bash("cd x && rm y").lasting_rules().is_empty());
        assert!(bash("ls && echo $(whoami)").lasting_rules().is_empty());
        assert!(bash("ls > out.txt").lasting_rules().is_empty());
    }

    #[test]
    fn commands_that_run_other_commands_get_no_lasting_rule() {
        for c in [
            "sudo apt update",
            "bash -c 'echo hi'",
            "sh -c 'rm -rf x'",
            "/usr/bin/env FOO=1 ls",
            "xargs echo",
            "npx prettier .",
            "python3 -c 'print(1)'",
            "python3.12 x.py",
            "timeout 5 ls",
            "cd app && sudo ls",
        ] {
            assert!(bash(c).lasting_rules().is_empty(), "{c}");
            assert_eq!(bash(c).lasting_rule(), None, "{c}");
        }
        assert_eq!(bash("make test").lasting_rules(), ["Bash(make:*)"]);
    }

    #[test]
    fn approved_removal_lifts_only_its_own_rules() {
        let all = removal_rules();
        let has = |rules: &[String], r: &str| rules.iter().any(|x| x == r);
        let left = removal_rules_except(&["rm -rf build".into()]);
        assert!(!has(&left, "Bash(rm:*)") && !has(&left, "Bash(* rm *)"));
        assert!(has(&left, "Bash(rmdir:*)"));
        assert!(has(&left, "PowerShell(Remove-Item:*)"));
        assert!(has(&left, "Bash(git clean:*)"));
        assert!(left.len() < all.len());
        let left = removal_rules_except(&["Remove-Item -Recurse .\\dist".into()]);
        assert!(!has(&left, "PowerShell(Remove-Item:*)"));
        assert!(has(&left, "Bash(rm:*)"));
        let left = removal_rules_except(&["find . -name '*.o' -delete".into()]);
        assert!(!has(&left, "Bash(* -delete)") && !has(&left, "Bash(* -delete *)"));
        assert!(has(&left, "Bash(rm:*)"));
        let left = removal_rules_except(&["git -C app clean -fd".into()]);
        assert!(!has(&left, "Bash(git -C * clean)") && !has(&left, "Bash(git -C * clean *)"));
        assert!(has(&left, "Bash(git rm:*)"));
        let left = removal_rules_except(&["make clean".into()]);
        assert!(has(&left, "Bash(git -C * clean *)"));
        assert_eq!(removal_rules_except(&[]), all);
    }

    #[test]
    fn allowing_everything_covers_files_and_remembers_other_tools() {
        let rule = |tool: &str| {
            Denial {
                tool: tool.into(),
                detail: String::new(),
                tool_use_id: String::new(),
            }
            .everything_rule()
        };
        assert!(free_tools(true).contains(&"Write".to_owned()));
        assert!(free_tools(false).contains(&"Read".to_owned()));
        assert!(!free_tools(false).contains(&"Write".to_owned()));
        for covered in ["Bash", "Read", "Edit", "WebFetch"] {
            assert_eq!(rule(covered), None, "{covered}");
        }
        assert_eq!(
            rule("mcp__unreal__list_toolsets").as_deref(),
            Some("mcp__unreal")
        );
        assert_eq!(rule("Monitor").as_deref(), Some("Monitor"));
    }

    #[test]
    fn once_rule_is_exact() {
        assert_eq!(bash("git status").once_rule(), "Bash(git status)");
        assert_eq!(bash("echo (x)").once_rule(), "Bash");
    }

    #[test]
    fn reads_denials_from_a_result() {
        let v: Value = serde_json::from_str(
            r#"{"type":"result","permission_denials":[{"tool_name":"Bash","tool_use_id":"t","tool_input":{"command":"rm victim.txt","description":"d"}}]}"#,
        )
        .unwrap();
        let d = parse_denials(&v);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].detail, "rm victim.txt");
        assert_eq!(d[0].tool_use_id, "t");
        assert!(d[0].is_removal());
    }
}
