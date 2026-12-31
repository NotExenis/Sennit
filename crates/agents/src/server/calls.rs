//! The tools as Claude sees them, and its calls taken apart.
use serde_json::{json, Value};
use std::time::Duration;

/// How long a command may take when Claude does not say, and at most.
const USUAL: Duration = Duration::from_secs(120);
const LONGEST: Duration = Duration::from_secs(600);
/// How long `BashOutput` may wait for something new.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// A search through the contents of files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Search {
    /// An extended regular expression.
    pub pattern: String,
    /// A file or folder; empty: the project.
    pub path: String,
    /// Only files with such a name.
    pub names: Option<String>,
    pub ignore_case: bool,
    /// The lines, not only the files.
    pub lines: bool,
    /// How many lines to show around each.
    pub around: u64,
    pub most: u64,
}

/// What Claude wants done on the server. Paths are as it wrote them: absolute, or from the project.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerCall {
    Run {
        command: String,
        limit: Duration,
        /// Answer at once and let it run.
        background: bool,
    },
    /// What a background command wrote since the last time.
    Output {
        id: String,
        wait: Duration,
    },
    Kill {
        id: String,
    },
    Read {
        path: String,
        /// The first line, from 1.
        from: usize,
        lines: usize,
    },
    Write {
        path: String,
        content: String,
    },
    Edit {
        path: String,
        old: String,
        new: String,
        all: bool,
    },
    Search(Search),
    Find {
        pattern: String,
        path: String,
    },
}

impl ServerCall {
    pub(super) fn parse(tool: &str, input: &Value) -> Result<Self, String> {
        let maybe = |k: &str| input[k].as_str().map(str::to_owned);
        let text = |k: &str| maybe(k).ok_or_else(|| format!("`{k}` is missing."));
        // Some models write numbers as text.
        let number = |k: &str| {
            let v = &input[k];
            v.as_f64()
                .or_else(|| v.as_str()?.trim().parse().ok())
                .filter(|n| *n >= 0.0)
                .map(|n| n as u64)
        };
        let yes = |k: &str| input[k] == true || input[k] == "true";
        let time = |k: &str| number(k).map(Duration::from_millis);
        Ok(match tool {
            "Bash" => Self::Run {
                command: text("command")?,
                limit: time("timeout").unwrap_or(USUAL).min(LONGEST),
                background: yes("run_in_background"),
            },
            "BashOutput" => Self::Output {
                id: text("bash_id")?,
                wait: time("wait").unwrap_or_default().min(LONGEST_WAIT),
            },
            "KillShell" => Self::Kill {
                id: text("bash_id")?,
            },
            "Read" => Self::Read {
                path: text("file_path")?,
                from: number("offset").unwrap_or(1).max(1) as usize,
                lines: number("limit").filter(|n| *n > 0).unwrap_or(2000) as usize,
            },
            "Write" => Self::Write {
                path: text("file_path")?,
                content: text("content")?,
            },
            "Edit" => Self::Edit {
                path: text("file_path")?,
                old: text("old_string")?,
                new: text("new_string")?,
                all: yes("replace_all"),
            },
            "Grep" => Self::Search(Search {
                pattern: text("pattern")?,
                path: maybe("path").unwrap_or_default(),
                names: maybe("glob").filter(|g| !g.is_empty()),
                ignore_case: yes("ignore_case"),
                lines: maybe("output_mode").as_deref() == Some("content"),
                around: number("context").unwrap_or(0).min(50),
                most: number("head_limit").filter(|n| *n > 0).unwrap_or(250),
            }),
            "Glob" => Self::Find {
                pattern: text("pattern")?,
                path: maybe("path").unwrap_or_default(),
            },
            _ => return Err(format!("There is no tool {tool}.")),
        })
    }
}

/// The answer to `tools/list`. `only_reads`: without those that change files.
pub(super) fn list(only_reads: bool) -> Vec<Value> {
    let s = |d: &str| json!({ "type": "string", "description": d });
    let n = |d: &str| json!({ "type": "number", "description": d });
    let b = |d: &str| json!({ "type": "boolean", "description": d });
    let path = "Absolute path on the server, or relative to the project folder";
    let tool = |name: &str, reads: bool, about: &str, input: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": about,
            "inputSchema": { "type": "object", "properties": input, "required": required },
            // Those that only read can run side by side.
            "annotations": { "readOnlyHint": reads },
            // Not only after a search for tools, and long answers whole: they are cut already.
            "_meta": { "anthropic/alwaysLoad": true, "anthropic/maxResultSizeChars": 200_000 },
        })
    };
    let mut all = vec![
        tool(
            "Bash",
            false,
            "Runs a command on the server and returns its output (stdout and stderr together). Uses bash, or sh where there is none. Each command starts anew in the project folder: `cd`, variables and functions do not carry over, so chain with `&&` or use absolute paths. There is no terminal and no input: use options such as `-y`, and `sudo -n`. Long output loses its middle: use head, tail or grep. Prefer Read, Edit, Write, Grep and Glob for files. To delete something, use a command of its own.\n\nWhen the time limit is over, the command and everything it started is ended. With `run_in_background` you get an id at once, for BashOutput and KillShell; it is ended when your reply is over. For something that has to keep running after that, use the server's service manager, or `nohup … >file 2>&1 &`.",
            json!({
                "command": s("The command"),
                "description": s("What it does, in a few plain words for the user"),
                "timeout": n("Time limit in milliseconds: 120000 if left out, at most 600000. Not for the background"),
                "run_in_background": b("Do not wait for it"),
            }),
            &["command"],
        ),
        tool(
            "BashOutput",
            true,
            "What a command in the background wrote since you last asked, and whether it still runs.",
            json!({
                "bash_id": s("The id you got for it"),
                "wait": n("Wait up to this many milliseconds (at most 60000) for it to end"),
            }),
            &["bash_id"],
        ),
        tool(
            "KillShell",
            false,
            "Ends a command in the background, with everything it started.",
            json!({ "bash_id": s("The id you got for it") }),
            &["bash_id"],
        ),
        tool(
            "Read",
            true,
            "Reads a file on the server: text with line numbers (number, tab, line), or a picture (png, jpg, gif, webp). At most 2000 lines at once. For a folder use `ls` or Glob.",
            json!({
                "file_path": s(path),
                "offset": n("The first line to read, from 1"),
                "limit": n("How many lines"),
            }),
            &["file_path"],
        ),
        tool(
            "Edit",
            false,
            "Replaces text in a file on the server. `old_string` has to be in the file exactly, with its indentation and without the line numbers of Read, and only once unless `replace_all` is set.",
            json!({
                "file_path": s(path),
                "old_string": s("The text to replace"),
                "new_string": s("What to put there"),
                "replace_all": b("Replace it everywhere in the file"),
            }),
            &["file_path", "old_string", "new_string"],
        ),
        tool(
            "Write",
            false,
            "Writes a whole file on the server, with the folders it needs. Read a file that is there already before you replace it, and prefer Edit for a change.",
            json!({ "file_path": s(path), "content": s("Everything the file is to hold") }),
            &["file_path", "content"],
        ),
        tool(
            "Grep",
            true,
            "Searches the contents of files on the server with `grep -E`. Leaves out .git, node_modules, target, __pycache__, .venv and binary files.",
            json!({
                "pattern": s("An extended regular expression (POSIX: use [0-9], not \\d)"),
                "path": s("The file or folder to search, else the project"),
                "glob": s("Only files with such a name, for example *.rs"),
                "output_mode": { "type": "string", "enum": ["files_with_matches", "content"], "description": "The files (usual), or the lines" },
                "context": n("Lines to show before and after each, with content"),
                "ignore_case": b("Do not tell capitals apart"),
                "head_limit": n("At most this many lines of output, 250 if left out"),
            }),
            &["pattern"],
        ),
        tool(
            "Glob",
            true,
            "Finds files on the server by their path, newest first, at most 200. Leaves out the same folders as Grep.",
            json!({
                "pattern": s("For example **/*.ts or src/*.{c,h}"),
                "path": s("The folder to look in, else the project"),
            }),
            &["pattern"],
        ),
    ];
    if only_reads {
        all.retain(|t| t["name"] != "Edit" && t["name"] != "Write");
    }
    all
}
