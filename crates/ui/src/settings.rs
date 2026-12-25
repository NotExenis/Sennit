//! User settings: a registry of definitions (what the settings page renders) and a typed
//! store on top of the app database (plain key/value strings).
use std::collections::HashMap;
use store::Db;

/// Presets for the agent's command allow-list: a label and the tool patterns it adds.
pub const TOOL_PRESETS: &[(&str, &[&str])] = &[
    (
        "Git (read-only)",
        &[
            "Bash(git status:*)",
            "Bash(git diff:*)",
            "Bash(git log:*)",
            "Bash(git show:*)",
        ],
    ),
    (
        "Cargo",
        &[
            "Bash(cargo build:*)",
            "Bash(cargo check:*)",
            "Bash(cargo test:*)",
            "Bash(cargo clippy:*)",
            "Bash(cargo fmt:*)",
        ],
    ),
    (
        "npm",
        &["Bash(npm test:*)", "Bash(npm run:*)", "Bash(npm ls:*)"],
    ),
    (
        "Python tests",
        &["Bash(pytest:*)", "Bash(python -m pytest:*)"],
    ),
    ("Make", &["Bash(make:*)"]),
    ("Web (fetch and search)", &["WebFetch", "WebSearch"]),
];

/// What kind of value a setting holds, with its default and limits.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    Bool {
        default: bool,
    },
    Int {
        default: i64,
        min: i64,
        max: i64,
        step: i64,
        unit: &'static str,
    },
    Choice {
        default: &'static str,
        /// (stored value, label)
        options: &'static [(&'static str, &'static str)],
    },
    Text {
        default: &'static str,
        placeholder: &'static str,
        multiline: bool,
    },
}

/// One setting as shown on the settings page.
#[derive(Debug, Clone, Copy)]
pub struct Def {
    pub key: &'static str,
    pub category: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub kind: Kind,
}

const fn b(
    key: &'static str,
    category: &'static str,
    title: &'static str,
    desc: &'static str,
    default: bool,
) -> Def {
    Def {
        key,
        category,
        title,
        desc,
        kind: Kind::Bool { default },
    }
}

#[allow(clippy::too_many_arguments)]
const fn n(
    key: &'static str,
    category: &'static str,
    title: &'static str,
    desc: &'static str,
    default: i64,
    min: i64,
    max: i64,
    step: i64,
    unit: &'static str,
) -> Def {
    Def {
        key,
        category,
        title,
        desc,
        kind: Kind::Int {
            default,
            min,
            max,
            step,
            unit,
        },
    }
}

/// Category names, in the order the page shows them.
pub const CATEGORIES: &[&str] = &[
    "General",
    "Editor",
    "Explorer",
    "Search",
    "Terminal",
    "Chat and agent",
    "Remote",
];

/// Every setting. The key is also the database key (the first few predate this registry).
pub const DEFS: &[Def] = &[
    // ---- General ----
    b("restore_workspace", "General", "Reopen the last folder at startup", "With its open files (cursor positions too), expanded folders, chat and terminal. Remote folders reconnect when the server lets you in without a prompt; their files are not reopened.", true),
    n("ui_font_size", "General", "Interface font size", "Text size of the whole interface (not the editor or terminal).", 14, 11, 20, 1, "px"),
    b("check_updates", "General", "Check for updates at startup", "Asks GitHub once, anonymously, whether a newer release exists and tells you. It never downloads or installs anything. Off by default; you can also check by hand under About.", false),
    Def {
        key: "chat_dock",
        category: "General",
        title: "Chat panel position",
        desc: "Left or right of the editor, or below it. You can also drag the bar on top of it, or drop another panel on it to swap places.",
        kind: Kind::Choice {
            default: "right",
            options: &[("left", "Left"), ("right", "Right"), ("bottom", "Bottom")],
        },
    },
    Def {
        key: "terminal_dock",
        category: "General",
        title: "Terminal position",
        desc: "Below the editor, or left or right of it. You can also drag the bar on top of it, or drop another panel on it to swap places.",
        kind: Kind::Choice {
            default: "bottom",
            options: &[("left", "Left"), ("right", "Right"), ("bottom", "Bottom")],
        },
    },
    b("show_status_bar", "General", "Show the status bar", "The thin bar at the bottom with account health and file info.", true),
    b("confirm_delete", "General", "Ask before moving files to the trash", "Local files only. Deleting on a server always asks.", true),
    // ---- Editor ----
    b("soft_wrap", "Editor", "Soft wrap", "Wrap long lines instead of scrolling sideways. Not used on files over 2,000 lines (it would freeze the editor).", false),
    b("line_numbers", "Editor", "Line numbers", "Show the line number gutter.", true),
    n("editor_font_size", "Editor", "Font size", "Text size of the code. Ctrl+mouse wheel over the code changes it too, Ctrl+0 resets it.", 13, 8, 32, 1, "px"),
    n("tab_size", "Editor", "Tab size", "Columns per indent level.", 4, 1, 8, 1, "columns"),
    b("insert_spaces", "Editor", "Indent with spaces", "Insert spaces when you press Tab. Turn off to insert tab characters.", true),
    b("file_indent", "Editor", "Follow each file's own style", "Use the indentation a project's .editorconfig asks for, or else what the file already has. Tab size and Indent with spaces are for files that show neither. The .editorconfig also decides about trailing whitespace and the final newline.", true),
    b("indent_guides", "Editor", "Indent guides", "Draw vertical lines at each indent level.", true),
    b("show_whitespace", "Editor", "Show whitespace", "Mark spaces and tabs.", false),
    b("code_folding", "Editor", "Code folding", "Let blocks be collapsed from the gutter.", true),
    b("auto_close_brackets", "Editor", "Close brackets and quotes automatically", "Typing ( [ { or a quote also inserts its partner.", true),
    b("smart_indent", "Editor", "Smart indent", "Keep the indentation of the previous line, and indent after an opening bracket.", true),
    b("lsp_enabled", "Editor", "Language servers", "Use the language servers installed on this computer (rust-analyzer, clangd, pyright, typescript-language-server, gopls and others) for problems, completion, hover, go to definition, references and rename. Local folders only; nothing is installed for you.", true),
    b("format_on_save", "Editor", "Format on save", "When you save with Ctrl+S, run the file's formatter first (rustfmt, ruff or black, prettier, gofmt, clang-format, shfmt or taplo), if it is installed.", false),
    b("trim_trailing_whitespace", "Editor", "Trim trailing whitespace on save", "Remove spaces and tabs at the end of lines when saving.", false),
    b("final_newline", "Editor", "Ensure a final newline on save", "End every saved file with exactly one newline.", false),
    Def {
        key: "auto_save",
        category: "Editor",
        title: "Auto save",
        desc: "Save changed files by themselves. Instantly saves a moment after you stop typing (a little later on remote servers). Trimming whitespace and the final newline are only applied when you save with Ctrl+S.",
        kind: Kind::Choice {
            default: "instant",
            options: &[("instant", "Instantly"), ("delay", "After a delay"), ("off", "Off")],
        },
    },
    n("auto_save_seconds", "Editor", "Auto save delay", "How long to wait after your last edit when auto save is set to After a delay.", 5, 1, 600, 1, "s"),
    n("max_file_mb", "Editor", "Largest file to open", "Bigger files are not opened in the editor.", 5, 1, 50, 1, "MB"),
    // ---- Explorer ----
    b("show_hidden_files", "Explorer", "Show hidden files", "Files and folders whose name starts with a dot.", true),
    Def {
        key: "hidden_folders",
        category: "Explorer",
        title: "Folders to hide",
        desc: "Comma-separated folder names left out of the tree, search and project detection.",
        kind: Kind::Text {
            default: ".git, target, node_modules, __pycache__, .venv",
            placeholder: ".git, node_modules",
            multiline: false,
        },
    },
    Def {
        key: "sort_order",
        category: "Explorer",
        title: "Sort order",
        desc: "How files and folders are ordered in the tree.",
        kind: Kind::Choice {
            default: "folders_first",
            options: &[("folders_first", "Folders first"), ("mixed", "Mixed")],
        },
    },
    Def {
        key: "sidebar_side",
        category: "Explorer",
        title: "Side bar position",
        desc: "Left or right of the editor, or below it. You can also drag the bar on top of it, or drop another panel on it to swap places.",
        kind: Kind::Choice {
            default: "left",
            options: &[("left", "Left"), ("right", "Right"), ("bottom", "Bottom")],
        },
    },
    n("sidebar_width", "Explorer", "Side bar width", "Starting width of the side bar when it has a side to itself. Drag the edge next to it to resize.", 256, 180, 640, 8, "px"),
    // ---- Search ----
    n("search_max_results", "Search", "Most results", "Project search stops after this many matches.", 300, 50, 5000, 50, "matches"),
    b("search_gitignore", "Search", "Skip files git ignores", "Project search leaves out what .gitignore files list, such as build output. Local folders only.", true),
    n("search_max_file_kb", "Search", "Largest file searched", "Bigger files are skipped by project search.", 1024, 64, 8192, 64, "KB"),
    // ---- Terminal ----
    n("terminal_font_size", "Terminal", "Font size", "Text size inside the terminal.", 13, 8, 28, 1, "px"),
    Def {
        key: "terminal_shell",
        category: "Terminal",
        title: "Shell",
        desc: "Full path of the shell to start (for example /bin/bash). Empty uses your login shell.",
        kind: Kind::Text {
            default: "",
            placeholder: "/bin/bash",
            multiline: false,
        },
    },
    n("terminal_scrollback", "Terminal", "Scrollback lines", "How much output each terminal remembers (applies to new terminals).", 5000, 500, 100_000, 500, "lines"),
    Def {
        key: "terminal_cursor",
        category: "Terminal",
        title: "Cursor style",
        desc: "Shape of the terminal cursor.",
        kind: Kind::Choice {
            default: "block",
            options: &[("block", "Block"), ("bar", "Bar"), ("underline", "Underline")],
        },
    },
    b("terminal_copy_on_select", "Terminal", "Copy on select", "Selecting text in the terminal copies it to the clipboard.", false),
    // ---- Chat and agent ----
    Def {
        key: "color_theme",
        category: "General",
        title: "Color theme",
        desc: "The app's own look. A theme from an extension, if you picked one, takes over.",
        kind: Kind::Choice {
            default: "dark",
            options: &[("dark", "Dark"), ("light", "Light")],
        },
    },
    n("chat_font_size", "Chat and agent", "Chat font size", "Text size of the conversation.", 14, 11, 22, 1, "px"),
    b("show_tool_calls", "Chat and agent", "Show tool calls", "List the files the agent read and the commands it ran in the conversation.", true),
    b("allow_edits", "Chat and agent", "Agent may edit files", "Lets the agent create and change files in the open folder. Same as the toggle in the title bar.", true),
    Def {
        key: "voice_language",
        category: "Chat and agent",
        title: "Language you speak",
        desc: "For the microphone. Detect knows 25 European languages. Pick Turkish, Chinese, Japanese or Korean if you speak that: they need another speech model, which is asked about first.",
        kind: Kind::Choice {
            default: "auto",
            options: &[
                ("auto", "Detect"), ("en", "English"), ("nl", "Dutch"), ("de", "German"), ("fr", "French"),
                ("es", "Spanish"), ("it", "Italian"), ("pt", "Portuguese"), ("pl", "Polish"), ("tr", "Turkish"),
                ("ru", "Russian"), ("uk", "Ukrainian"), ("zh", "Chinese"), ("ja", "Japanese"), ("ko", "Korean"),
            ],
        },
    },
    b("voice_send", "Chat and agent", "Send what you say right away", "When you finish speaking, send the message instead of leaving it in the box to check first.", false),
    b("voice_replies", "Chat and agent", "Read replies aloud", "When you sent the message by speaking, read the reply with this computer's own voice. On Linux this needs espeak-ng.", false),
    Def {
        key: "assistant_side",
        category: "Chat and agent",
        title: "Place of the assistant on screen",
        desc: "Where the floating assistant sits. Takes effect when it next folds or unfolds.",
        kind: Kind::Choice {
            default: "top",
            options: &[("top", "Top middle"), ("right", "Right"), ("left", "Left")],
        },
    },
    b("assistant_quick", "Chat and agent", "Quick assistant", "The assistant on screen does each step the moment it is thought of, and presses buttons by name instead of by picture. Tasks with files, commands or the web still go to the full agent. Off: everything goes to the full agent, which is slower.", true),
    Def {
        key: "assistant_model",
        category: "Chat and agent",
        title: "Model of the quick assistant",
        desc: "Haiku is the fastest, Opus the most careful.",
        kind: Kind::Choice {
            default: "sonnet",
            options: &[("haiku", "Haiku"), ("sonnet", "Sonnet"), ("opus", "Opus"), ("chat", "Same as in the chat")],
        },
    },
    b("assistant_listen", "Chat and agent", "Assistant keeps the conversation going", "After you talked to the assistant on screen, it listens again by itself when it has answered. Nothing said for a while ends it. Off: it only listens when you hold the shortcut or press the microphone.", false),
    b("agent_allow_all", "Chat and agent", "Run commands without asking", "Claude runs any command, uses the web, and opens files outside the project (and changes them, if it may edit files) without asking. Deleting files and folders is still always asked about, every time. Off: each new kind of command is asked about.", true),
    b("agent_ask_first_command", "Chat and agent", "Ask before an account's first command", "The first time each account wants to run a command on this PC, ask once. After you allow it, that account runs commands without asking (deleting is still asked).", false),
    b("cursor_shell", "Chat and agent", "Cursor may run shell commands", "Passes --force to Cursor, which then runs any command it chooses without asking. Off by default.", false),
    Def {
        key: "agent_instructions",
        category: "Chat and agent",
        title: "Standing instructions",
        desc: "Added to the start of every new agent session, for example your coding conventions.",
        kind: Kind::Text {
            default: "",
            placeholder: "Always answer briefly. Prefer small, tested changes.",
            multiline: true,
        },
    },
    n("transcript_chars", "Chat and agent", "History replayed when switching accounts", "Characters of recent conversation sent to the new account.", 16_000, 4_000, 200_000, 4_000, "chars"),
    // ---- Remote ----
    n("ssh_persist_hours", "Remote", "Keep connections open for", "How long an idle ssh connection stays open for reuse.", 4, 1, 24, 1, "h"),
    n("ssh_connect_timeout", "Remote", "Connect timeout", "How long to wait for a server before giving up.", 8, 3, 60, 1, "s"),
    n("sshfs_cache_seconds", "Remote", "Folder cache for the AI", "How long the mounted remote folder caches listings. Lower is fresher, higher is faster.", 5, 0, 60, 1, "s"),
];

/// Looks up a setting's definition.
pub fn def(key: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.key == key)
}

/// The stored form of `raw` for `def`: bools as `on`/`off`, numbers clamped, a choice that
/// exists, text kept as typed (bounded). Invalid input becomes the default.
pub fn normalize(def: &Def, raw: &str) -> String {
    match def.kind {
        Kind::Bool { default } => {
            let v = match raw.trim() {
                "on" | "true" => true,
                "off" | "false" => false,
                _ => default,
            };
            (if v { "on" } else { "off" }).to_string()
        }
        Kind::Int {
            default, min, max, ..
        } => raw
            .trim()
            .parse::<i64>()
            .unwrap_or(default)
            .clamp(min, max)
            .to_string(),
        Kind::Choice { default, options } => {
            let r = raw.trim();
            options
                .iter()
                .find(|(v, _)| *v == r)
                .map_or(default, |(v, _)| *v)
                .to_string()
        }
        Kind::Text { .. } => raw.chars().take(4000).collect(),
    }
}

fn default_string(def: &Def) -> String {
    match def.kind {
        Kind::Bool { default } => (if default { "on" } else { "off" }).to_string(),
        Kind::Int { default, .. } => default.to_string(),
        Kind::Choice { default, .. } => default.to_string(),
        Kind::Text { default, .. } => default.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Settings {
    values: HashMap<String, String>,
    /// Tool patterns Claude may use without asking (`--allowedTools`); edited as a list.
    pub allowed_tools: Vec<String>,
    /// Accounts the user let run commands (see `agent_ask_first_command`).
    commands_ok: Vec<i64>,
}

impl Settings {
    pub fn load(db: &Db) -> Self {
        let mut s = Self::default();
        for d in DEFS {
            if let Some(raw) = db.get_setting(d.key).ok().flatten() {
                s.values.insert(d.key.to_string(), normalize(d, &raw));
            }
        }
        s.allowed_tools = db
            .get_setting("agent_allowed_tools")
            .ok()
            .flatten()
            .map(|t| {
                t.lines()
                    .filter(|l| validate_tool(l).is_ok() && !agents::is_removal_rule(l))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        s.commands_ok = db
            .get_setting("agent_commands_ok")
            .ok()
            .flatten()
            .map(|t| {
                t.split(',')
                    .filter_map(|id| id.trim().parse().ok())
                    .collect()
            })
            .unwrap_or_default();
        s
    }

    /// Whether this account may run commands (other than removals) without asking.
    pub fn commands_free(&self, account_id: i64) -> bool {
        self.bool("agent_allow_all")
            && (!self.bool("agent_ask_first_command") || self.commands_ok.contains(&account_id))
    }

    /// Whether the next question for this account is its first-command question.
    pub fn first_command_pending(&self, account_id: i64) -> bool {
        self.bool("agent_allow_all")
            && self.bool("agent_ask_first_command")
            && !self.commands_ok.contains(&account_id)
    }

    /// Remembers that this account may run commands on this PC.
    pub fn allow_commands_for(&mut self, db: &Db, account_id: i64) {
        if !self.commands_ok.contains(&account_id) {
            self.commands_ok.push(account_id);
            let ids: Vec<String> = self.commands_ok.iter().map(i64::to_string).collect();
            let _ = db.set_setting("agent_commands_ok", &ids.join(","));
        }
    }

    /// The stored value, or the default.
    fn raw(&self, key: &str) -> String {
        match self.values.get(key) {
            Some(v) => v.clone(),
            None => def(key).map(default_string).unwrap_or_default(),
        }
    }

    pub fn bool(&self, key: &str) -> bool {
        self.raw(key) == "on"
    }

    pub fn int(&self, key: &str) -> i64 {
        self.raw(key).parse().unwrap_or(0)
    }

    /// Text and choice settings.
    pub fn text(&self, key: &str) -> String {
        self.raw(key)
    }

    /// Sets and saves a value (normalized). Unknown keys are ignored.
    pub fn set(&mut self, db: &Db, key: &str, raw: &str) {
        let Some(d) = def(key) else {
            return;
        };
        let v = normalize(d, raw);
        let _ = db.set_setting(key, &v);
        self.values.insert(key.to_string(), v);
    }

    pub fn is_default(&self, key: &str) -> bool {
        match (self.values.get(key), def(key)) {
            (Some(v), Some(d)) => *v == default_string(d),
            _ => true,
        }
    }

    pub fn reset(&mut self, db: &Db, key: &str) {
        if let Some(d) = def(key) {
            let _ = db.set_setting(key, &default_string(d));
        }
        self.values.remove(key);
    }

    pub fn save_tools(&self, db: &Db) {
        let _ = db.set_setting("agent_allowed_tools", &self.allowed_tools.join("\n"));
    }

    /// Adds a tool pattern (no duplicates). Returns an error message if it is not valid.
    pub fn add_tool(&mut self, pattern: &str) -> Result<(), String> {
        let p = pattern.trim();
        validate_tool(p).map_err(str::to_owned)?;
        if agents::is_removal_rule(p) {
            return Err("Commands that delete things are always asked about, so they cannot be allowed in advance.".into());
        }
        if !self.allowed_tools.iter().any(|t| t == p) {
            self.allowed_tools.push(p.to_owned());
        }
        Ok(())
    }

    /// Adds every pattern of a preset.
    pub fn add_preset(&mut self, patterns: &[&str]) {
        for p in patterns {
            let _ = self.add_tool(p);
        }
    }

    /// Folder names to hide, from the comma-separated setting.
    pub fn hidden_folders(&self) -> Vec<String> {
        self.text("hidden_folders")
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && !s.contains('/'))
            .collect()
    }
}

/// Whether a setting matches the search box text (title, description or category).
pub fn matches_filter(d: &Def, filter: &str) -> bool {
    let f = filter.trim().to_lowercase();
    f.is_empty()
        || d.title.to_lowercase().contains(&f)
        || d.desc.to_lowercase().contains(&f)
        || d.category.to_lowercase().contains(&f)
        || d.key.contains(&f)
}

/// A tool pattern as the Claude CLI takes it: `Name` or `Name(rule)`. Anything that
/// could be read as a command-line flag or spans lines is rejected.
pub fn validate_tool(p: &str) -> Result<(), &'static str> {
    let name_end = p.find('(').unwrap_or(p.len());
    let name = &p[..name_end];
    let name_ok = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit() || c == '-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if p.is_empty() || p.len() > 200 || p.contains('\n') || p.contains('\0') {
        Err("Enter a tool pattern like Bash(git status:*).")
    } else if !name_ok {
        Err("A pattern starts with a tool name, for example Bash(...) or WebFetch.")
    } else if name_end < p.len() && !p.ends_with(')') {
        Err("Close the parenthesis: Bash(git status:*).")
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn registry_is_consistent() {
        let mut keys = std::collections::HashSet::new();
        for d in DEFS {
            assert!(keys.insert(d.key), "duplicate key {}", d.key);
            assert!(
                CATEGORIES.contains(&d.category),
                "{} has an unknown category",
                d.key
            );
            // The default must survive normalization unchanged.
            assert_eq!(
                normalize(d, &default_string(d)),
                default_string(d),
                "{}",
                d.key
            );
            match d.kind {
                Kind::Int {
                    default,
                    min,
                    max,
                    step,
                    ..
                } => {
                    assert!(min <= default && default <= max && step > 0, "{}", d.key)
                }
                Kind::Choice { default, options } => {
                    assert!(options.iter().any(|(v, _)| *v == default), "{}", d.key)
                }
                _ => {}
            }
        }
    }

    #[core::prelude::v1::test]
    fn normalizes_each_kind() {
        let int = def("tab_size").unwrap();
        assert_eq!(normalize(int, "99"), "8");
        assert_eq!(normalize(int, "0"), "1");
        assert_eq!(normalize(int, "x"), "4");
        let choice = def("terminal_cursor").unwrap();
        assert_eq!(normalize(choice, "bar"), "bar");
        assert_eq!(normalize(choice, "wavy"), "block");
        let flag = def("soft_wrap").unwrap();
        assert_eq!(normalize(flag, "true"), "on");
        assert_eq!(normalize(flag, "maybe"), "off");
    }

    #[core::prelude::v1::test]
    fn typed_getters_set_reset_and_persist() {
        let db = Db::open_in_memory().unwrap();
        let mut s = Settings::load(&db);
        assert!(s.bool("line_numbers") && !s.bool("soft_wrap"));
        assert_eq!(s.int("tab_size"), 4);
        s.set(&db, "tab_size", "2");
        s.set(&db, "soft_wrap", "on");
        s.set(&db, "terminal_shell", "/bin/bash");
        s.set(&db, "no_such_setting", "x");
        assert!(!s.is_default("tab_size"));
        let again = Settings::load(&db);
        assert_eq!(again.int("tab_size"), 2);
        assert!(again.bool("soft_wrap"));
        assert_eq!(again.text("terminal_shell"), "/bin/bash");
        let mut s = again;
        s.reset(&db, "tab_size");
        assert_eq!(s.int("tab_size"), 4);
        assert!(s.is_default("tab_size"));
        assert_eq!(Settings::load(&db).int("tab_size"), 4);
    }

    #[core::prelude::v1::test]
    fn old_stored_values_still_load() {
        // Settings saved by earlier versions used on/off and the same keys.
        let db = Db::open_in_memory().unwrap();
        db.set_setting("restore_workspace", "off").unwrap();
        db.set_setting("allow_edits", "off").unwrap();
        db.set_setting("agent_allowed_tools", "Bash(make:*)\n--bad\nWebFetch")
            .unwrap();
        let s = Settings::load(&db);
        assert!(!s.bool("restore_workspace") && !s.bool("allow_edits"));
        assert_eq!(s.allowed_tools, ["Bash(make:*)", "WebFetch"]);
    }

    #[core::prelude::v1::test]
    fn commands_run_freely_by_default_and_first_command_is_per_account() {
        let db = Db::open_in_memory().unwrap();
        let mut s = Settings::load(&db);
        assert!(s.commands_free(1) && !s.first_command_pending(1));
        s.set(&db, "agent_ask_first_command", "on");
        assert!(!s.commands_free(1) && s.first_command_pending(1));
        s.allow_commands_for(&db, 1);
        assert!(s.commands_free(1) && !s.first_command_pending(1));
        assert!(!s.commands_free(2) && s.first_command_pending(2));
        let s = Settings::load(&db);
        assert!(s.commands_free(1) && !s.commands_free(2));
        let mut s = s;
        s.set(&db, "agent_allow_all", "off");
        assert!(!s.commands_free(1) && !s.first_command_pending(2));
    }

    #[core::prelude::v1::test]
    fn hidden_folders_parse_and_filter_matches() {
        let db = Db::open_in_memory().unwrap();
        let mut s = Settings::load(&db);
        assert!(s.hidden_folders().iter().any(|f| f == "node_modules"));
        s.set(&db, "hidden_folders", " .git ,build,, a/b ");
        assert_eq!(s.hidden_folders(), [".git", "build"]);
        let d = def("soft_wrap").unwrap();
        assert!(
            matches_filter(d, "WRAP") && matches_filter(d, "editor") && !matches_filter(d, "ssh")
        );
        assert!(matches_filter(d, ""));
    }

    #[core::prelude::v1::test]
    fn validates_tool_patterns() {
        for ok in [
            "Bash(git status:*)",
            "WebFetch",
            "Edit",
            "mcp__srv__tool",
            "Bash(echo:*)",
        ] {
            assert!(validate_tool(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "-x",
            "--allowedTools",
            "Bash(git",
            "(x)",
            "1Bash",
            "a\nb",
            "Bash (x)",
        ] {
            assert!(validate_tool(bad).is_err(), "{bad:?}");
        }
    }

    #[core::prelude::v1::test]
    fn add_tool_dedupes_and_presets_are_valid() {
        let mut s = Settings::default();
        s.add_tool(" Bash(make:*) ").unwrap();
        s.add_tool("Bash(make:*)").unwrap();
        assert_eq!(s.allowed_tools, ["Bash(make:*)"]);
        assert!(s.add_tool("--bad").is_err());
        for (_, patterns) in TOOL_PRESETS {
            for p in *patterns {
                assert!(validate_tool(p).is_ok(), "{p}");
            }
        }
    }
}
