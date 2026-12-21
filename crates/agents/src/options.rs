//! Claude Code's own command-line options, taken over by `sennit` so a chat can be started the
//! way `claude` would be: `sennit --model opus --system-prompt-file review.md`.
//!
//! Options are checked against a table rather than passed on blindly: some only make sense in a
//! terminal, and some would get around what the app promises (it always asks before deleting).
use crate::models::{is_valid_id, CLAUDE_EFFORTS, CODEX_EFFORTS};
use serde_json::{json, Value};
use std::path::Path;

/// What one chat was started with, kept with it so every later turn runs the same way.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatOptions {
    /// Whose model and effort these are (the UI's name for the provider).
    pub provider: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Checked Claude options, each as `--flag` or `--flag=value`.
    pub args: Vec<String>,
}

/// Which earlier chat to open.
#[derive(Debug, Clone, PartialEq)]
pub enum Resume {
    /// `--continue`: the latest one in the folder.
    Latest,
    /// `--resume <id or title>`.
    Find(String),
    /// `--resume` alone: let the user pick.
    Pick,
}

/// A command line, split into Claude's options and everything else.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parsed {
    pub options: ChatOptions,
    pub name: Option<String>,
    /// `--account`: which of the app's accounts to use.
    pub account: Option<String>,
    pub resume: Option<Resume>,
    /// Arguments that are not options: files, folders, or a prompt.
    pub words: Vec<String>,
    pub help: bool,
    pub version: bool,
}

/// What a value of an option is.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    /// A path that has to exist, made absolute (the CLI may run in another folder).
    Path,
    /// A path if such a file exists, else text (a JSON string).
    PathOrText,
}

enum Rule {
    /// Passed on: no value, one value, one or more values.
    Flag,
    One(Kind),
    Many(Kind),
    /// Already the case in the app.
    Ignore,
    /// Not available, and why.
    No(&'static str),
}

const TERMINAL: &str = "it only makes sense for `claude` in a terminal";
const SCRIPTS: &str = "it is for scripts: use `claude -p` itself";
const REMOTE: &str = "Sennit runs Claude on this computer";
const SESSIONS: &str = "Sennit keeps track of the sessions itself";
const ASKS: &str = "Sennit always asks before anything is deleted. \
     To allow other commands, use Settings > Agent";

fn rule(name: &str) -> Option<Rule> {
    use Kind::*;
    use Rule::*;
    Some(match name {
        "--system-prompt" | "--agent" | "--fallback-model" | "--setting-sources" => One(Text),
        "--autocompact" | "--plugin-url" | "--system-prompt-snapshot" => One(Text),
        "--system-prompt-file" | "--plugin-dir" => One(Path),
        "--settings" | "--agents" => One(PathOrText),
        "--add-dir" => Many(Path),
        "--mcp-config" => Many(PathOrText),
        "--allowedTools" | "--disallowedTools" | "--tools" | "--betas" => Many(Text),
        "--strict-mcp-config" | "--disable-slash-commands" | "--restricted" | "--safe-mode" => Flag,
        "--chrome" | "--no-chrome" | "--exclude-dynamic-system-prompt-sections" => Flag,
        "--verbose" | "--ide" => Ignore,
        "--dangerously-skip-permissions" | "--allow-dangerously-skip-permissions" => No(ASKS),
        "--print" | "--output-format" | "--input-format" | "--include-partial-messages" => {
            No(SCRIPTS)
        }
        "--include-hook-events" | "--replay-user-messages" | "--json-schema" => No(SCRIPTS),
        "--max-budget-usd" | "--no-session-persistence" | "--permission-prompts" => No(SCRIPTS),
        "--forward-subagent-text" | "--prompt-suggestions" => No(SCRIPTS),
        "--session-id" | "--fork-session" | "--from-pr" | "--allow-account-switch" => No(SESSIONS),
        "--cloud" | "--teleport" | "--environment" | "--remote-control" | "--file" => No(REMOTE),
        "--remote-control-session-name-prefix" => No(REMOTE),
        "--background" | "--tmux" | "--ax-screen-reader" | "--brief" | "--desktop" => No(TERMINAL),
        "--debug" | "--debug-file" => No(TERMINAL),
        "--worktree" => No("make the worktree with git and open its folder instead"),
        "--bare" => No("it needs an API key, and Sennit works with your subscription"),
        _ => return None,
    })
}

/// The one spelling used from here on.
fn full_name(name: &str) -> &str {
    match name {
        "-c" => "--continue",
        "-r" => "--resume",
        "-n" => "--name",
        "-h" => "--help",
        "-v" | "-V" => "--version",
        "-p" => "--print",
        "-d" => "--debug",
        "-w" => "--worktree",
        "--bg" => "--background",
        "--allowed-tools" => "--allowedTools",
        "--disallowed-tools" => "--disallowedTools",
        other => other,
    }
}

const PERMISSION_MODES: &[&str] = &[
    "acceptEdits",
    "auto",
    "default",
    "dontAsk",
    "manual",
    "plan",
];

/// Subcommands of `claude`, which would otherwise be taken for a prompt.
const SUBCOMMANDS: &[&str] = &[
    "agents",
    "attach",
    "auth",
    "auto-mode",
    "doctor",
    "gateway",
    "import",
    "install",
    "logs",
    "mcp",
    "plugin",
    "plugins",
    "purge",
    "respawn",
    "setup-token",
    "ultrareview",
    "update",
    "upgrade",
];

/// Whether `word` alone on the command line means one of `claude`'s subcommands.
pub fn is_subcommand(word: &str) -> bool {
    SUBCOMMANDS.contains(&word)
}

/// The arguments still to be read.
struct Args {
    rest: std::iter::Peekable<std::vec::IntoIter<String>>,
}

impl Args {
    /// The value of option `name`: what followed its `=`, else the next argument.
    fn one(&mut self, name: &str, given: Option<String>) -> Result<String, String> {
        given
            .or_else(|| self.rest.next())
            .ok_or_else(|| format!("{name} needs a value"))
    }

    /// The next argument, unless it is an option.
    fn plain(&mut self) -> Option<String> {
        self.rest.next_if(|a| !a.starts_with('-'))
    }

    fn many(&mut self, name: &str, given: Option<String>) -> Result<Vec<String>, String> {
        let has_given = given.is_some();
        let mut out = vec![self.one(name, given)?];
        if !has_given {
            out.extend(std::iter::from_fn(|| self.plain()));
        }
        Ok(out)
    }
}

fn check(name: &str, value: String, kind: Kind, cwd: &Path) -> Result<String, String> {
    let path = cwd.join(&value);
    let exists = !value.is_empty() && path.exists();
    match kind {
        Kind::Text => Ok(value),
        Kind::PathOrText if !exists => Ok(value),
        Kind::Path if !exists => Err(format!("{name}: there is no {}", path.display())),
        _ => Ok(std::path::absolute(&path)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()),
    }
}

/// Reads a command line. Relative paths are taken from `cwd`. The error is one sentence for the
/// user.
pub fn parse(args: Vec<String>, cwd: &Path) -> Result<Parsed, String> {
    let mut out = Parsed::default();
    let mut args = Args {
        rest: args.into_iter().peekable(),
    };
    while let Some(arg) = args.rest.next() {
        if arg == "--" {
            out.words.extend(args.rest.by_ref());
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            out.words.push(arg);
            continue;
        }
        let (name, given) = match arg.split_once('=') {
            Some((n, v)) => (n.to_string(), Some(v.to_string())),
            None => (arg.clone(), None),
        };
        let name = full_name(&name);
        match name {
            "--help" => out.help = true,
            "--version" => out.version = true,
            "--continue" => out.resume = Some(Resume::Latest),
            "--resume" => {
                let which = given.or_else(|| args.plain());
                out.resume = Some(which.map_or(Resume::Pick, Resume::Find));
            }
            "--name" => out.name = Some(args.one(name, given)?),
            "--account" => out.account = Some(args.one(name, given)?),
            "--model" => {
                let v = args.one(name, given)?;
                if !is_valid_id(&v) {
                    return Err(format!("\u{201c}{v}\u{201d} is not a model name"));
                }
                out.options.model = Some(v);
            }
            "--effort" => {
                let v = args.one(name, given)?;
                if !CLAUDE_EFFORTS.contains(&v.as_str()) && !CODEX_EFFORTS.contains(&v.as_str()) {
                    return Err(format!("--effort is one of {}", CLAUDE_EFFORTS.join(", ")));
                }
                out.options.effort = Some(v);
            }
            "--permission-mode" => {
                let v = args.one(name, given)?;
                if v == "bypassPermissions" {
                    return Err(format!("{name} {v} is not available: {ASKS}."));
                }
                if !PERMISSION_MODES.contains(&v.as_str()) {
                    return Err(format!("{name} is one of {}", PERMISSION_MODES.join(", ")));
                }
                out.options.args.push(format!("{name}={v}"));
            }
            "--append-system-prompt" => {
                let v = args.one(name, given)?;
                out.options.args.push(format!("{name}={v}"));
            }
            // Read now, like `claude` does: the text is joined with the app's own.
            "--append-system-prompt-file" => {
                let v = check(name, args.one(name, given)?, Kind::Path, cwd)?;
                let text = std::fs::read_to_string(&v).map_err(|e| format!("{v}: {e}"))?;
                let text = text.trim();
                out.options
                    .args
                    .push(format!("--append-system-prompt={text}"));
            }
            _ => match rule(name) {
                Some(Rule::Flag) => out.options.args.push(name.to_string()),
                Some(Rule::One(kind)) => {
                    let v = check(name, args.one(name, given)?, kind, cwd)?;
                    out.options.args.push(format!("{name}={v}"));
                }
                Some(Rule::Many(kind)) => {
                    for v in args.many(name, given)? {
                        let v = check(name, v, kind, cwd)?;
                        out.options.args.push(format!("{name}={v}"));
                    }
                }
                Some(Rule::Ignore) => {}
                Some(Rule::No(why)) => return Err(format!("{name} is not available: {why}.")),
                None => return Err(format!("there is no option {name} (see sennit --help)")),
            },
        }
    }
    Ok(out)
}

impl ChatOptions {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.effort.is_none() && self.args.is_empty()
    }

    pub fn to_json(&self) -> String {
        json!({
            "provider": self.provider, "model": self.model, "effort": self.effort,
            "args": self.args,
        })
        .to_string()
    }

    /// Reads what `to_json` wrote; `None` if it is something else.
    pub fn from_json(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        let id = |k: &str| v[k].as_str().filter(|s| is_valid_id(s)).map(str::to_owned);
        Some(Self {
            provider: v["provider"].as_str()?.to_owned(),
            model: id("model"),
            effort: id("effort"),
            args: v["args"]
                .as_array()?
                .iter()
                .filter_map(|a| a.as_str().map(str::to_owned))
                .collect(),
        })
    }

    /// The Claude options as one short line: paths by their file name, long texts cut.
    pub fn summary(&self) -> String {
        const MAX: usize = 40;
        let short = |arg: &String| {
            let Some((name, value)) = arg.split_once('=') else {
                return arg.clone();
            };
            let path = Path::new(value);
            let value = match path.file_name() {
                Some(f) if path.is_absolute() => f.to_string_lossy().into_owned(),
                _ => value.split_whitespace().collect::<Vec<_>>().join(" "),
            };
            if value.chars().count() > MAX {
                let cut: String = value.chars().take(MAX).collect();
                format!("{name} {}…", cut.trim_end())
            } else {
                format!("{name} {value}")
            }
        };
        self.args.iter().map(short).collect::<Vec<_>>().join(" · ")
    }
}

/// Splits a chat's arguments into the texts to add to the system prompt and the rest.
pub(crate) fn split_appended(args: &[String]) -> (Vec<&str>, Vec<&str>) {
    let mut texts = Vec::new();
    let mut rest = Vec::new();
    for a in args {
        match a.strip_prefix("--append-system-prompt=") {
            Some(t) => texts.push(t),
            None => rest.push(a.as_str()),
        }
    }
    (texts, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str], cwd: &Path) -> Result<Parsed, String> {
        parse(args.iter().map(|s| s.to_string()).collect(), cwd)
    }

    fn dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sennit-test-opt-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reads_what_claude_would() {
        let d = dir("read");
        std::fs::write(d.join("sp.md"), "Be brief.").unwrap();
        std::fs::write(d.join("more.md"), "Use tabs.\n").unwrap();
        let p = read(
            &[
                "--model",
                "sonnet",
                "--effort=high",
                "--system-prompt-file",
                "sp.md",
                "--append-system-prompt-file",
                "more.md",
                "--allowed-tools",
                "Bash(git *)",
                "Edit",
                "--strict-mcp-config",
                "--permission-mode",
                "plan",
                "-n",
                "Review",
                "fix it",
            ],
            &d,
        )
        .unwrap();
        assert_eq!(p.options.model.as_deref(), Some("sonnet"));
        assert_eq!(p.options.effort.as_deref(), Some("high"));
        let file = format!("--system-prompt-file={}", d.join("sp.md").display());
        assert_eq!(
            p.options.args,
            [
                file.as_str(),
                "--append-system-prompt=Use tabs.",
                "--allowedTools=Bash(git *)",
                "--allowedTools=Edit",
                "--strict-mcp-config",
                "--permission-mode=plan",
            ]
        );
        assert_eq!(p.name.as_deref(), Some("Review"));
        assert_eq!(p.words, ["fix it"]);
        assert_eq!(
            split_appended(&p.options.args).0,
            ["Use tabs."],
            "joined with the app's own text"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn resume_takes_an_optional_value() {
        let d = Path::new("/");
        let resume = |a: &[&str]| read(a, d).unwrap().resume;
        assert_eq!(resume(&["-c"]), Some(Resume::Latest));
        assert_eq!(resume(&["-r"]), Some(Resume::Pick));
        assert_eq!(resume(&["--resume", "--model", "opus"]), Some(Resume::Pick));
        assert_eq!(resume(&["-r", "abc"]), Some(Resume::Find("abc".into())));
        assert_eq!(resume(&["--resume=a"]), Some(Resume::Find("a".into())));
        // A value may start with a dash, and nothing after `--` is an option.
        let p = read(&["--system-prompt", "- be brief", "--", "-x"], d).unwrap();
        assert_eq!(p.options.args, ["--system-prompt=- be brief"]);
        assert_eq!(p.words, ["-x"]);
    }

    #[test]
    fn refuses_what_it_cannot_do() {
        let d = Path::new("/");
        for bad in [
            &["--dangerously-skip-permissions"][..],
            &["--permission-mode", "bypassPermissions"],
            &["--permission-mode=whatever"],
            &["-p", "hi"],
            &["--bare"],
            &["--no-such-option"],
            &["--model"],
            &["--model", "--help"],
            &["--effort", "huge"],
            &["--system-prompt-file", "no/such/file.md"],
        ] {
            assert!(read(bad, d).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn options_survive_storage_and_read_well() {
        let o = ChatOptions {
            provider: "Claude".into(),
            model: Some("opus".into()),
            effort: None,
            args: vec![
                "--system-prompt=a\nb".into(),
                "--strict-mcp-config".into(),
                format!("--agent={}", "x".repeat(60)),
            ],
        };
        assert_eq!(ChatOptions::from_json(&o.to_json()), Some(o.clone()));
        assert_eq!(ChatOptions::from_json("{}"), None);
        assert_eq!(
            o.summary(),
            format!(
                "--system-prompt a b · --strict-mcp-config · --agent {}…",
                "x".repeat(40)
            )
        );
        assert!(ChatOptions::default().is_empty() && !o.is_empty());
    }
}
