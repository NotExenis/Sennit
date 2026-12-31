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
    "Appearance",
    "Editor",
    "Explorer",
    "Search",
    "Terminal",
    "Chat and agent",
    "Remote",
    "Panes",
];

/// Every setting. The key is also the database key (the first few predate this registry).
pub const DEFS: &[Def] = &[
    // ---- General ----
    b("restore_workspace", "General", "Reopen the last folder at startup", "With its open files (cursor positions too), expanded folders, chat and terminal. Remote folders reconnect when the server lets you in without a prompt; their files are not reopened.", true),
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
    b("show_rail", "General", "Show the left bar", "The strip of buttons for Explorer, Search, Chats and the pages. The command palette opens all of them without it.", true),
    Def {
        key: "rail_side",
        category: "General",
        title: "Left bar position",
        desc: "Which edge of the window it is on.",
        kind: Kind::Choice {
            default: "left",
            options: &[("left", "Left"), ("right", "Right")],
        },
    },
    Def {
        key: "rail_names",
        category: "General",
        title: "Names in the left bar",
        desc: "Shows what each button is, below its icon or beside it.",
        kind: Kind::Choice {
            default: "hidden",
            options: &[("hidden", "Icons only"), ("below", "Below"), ("beside", "Beside")],
        },
    },
    Def {
        key: "rail_size",
        category: "General",
        title: "Size of the left bar",
        desc: "Of its buttons and icons.",
        kind: Kind::Choice {
            default: "normal",
            options: &[("small", "Small"), ("normal", "Normal"), ("large", "Large")],
        },
    },
    b("rail_badges", "General", "Counts in the left bar", "How many files git sees as changed, and how many chats have a new reply or need your OK.", true),
    b("show_status_bar", "General", "Show the status bar", "The thin bar at the bottom with account health and file info.", true),
    b("confirm_delete", "General", "Ask before moving files to the trash", "Local files only. Deleting on a server always asks.", true),
    // ---- Appearance ----
    b("follow_system", "Appearance", "Follow the system's light and dark mode", "Switches between two themes together with your desktop. Choose the two above when this is on.", false),
    Def {
        key: "corners",
        category: "Appearance",
        title: "Corners",
        desc: "Of buttons, cards, messages and menus.",
        kind: Kind::Choice {
            default: "round",
            options: &[("round", "Round"), ("slight", "Slightly round"), ("square", "Square")],
        },
    },
    Def {
        key: "density",
        category: "Appearance",
        title: "Space in lists",
        desc: "Height of the rows in the file tree, the chat list and Source Control.",
        kind: Kind::Choice {
            default: "normal",
            options: &[("compact", "Compact"), ("normal", "Normal"), ("roomy", "Roomy")],
        },
    },
    b("file_icon_colors", "Appearance", "Colored file icons", "Gives the icons in the file tree and on tabs a color per kind of file.", false),
    n("ui_font_size", "Appearance", "Interface font size", "Text size of the whole interface (not the editor or terminal).", 14, 11, 20, 1, "px"),
    Def {
        key: "ui_font",
        category: "Appearance",
        title: "Interface font",
        desc: "Name of an installed font for menus, lists and chats. Empty uses the default.",
        kind: Kind::Text {
            default: "",
            placeholder: "Inter",
            multiline: false,
        },
    },
    Def {
        key: "code_font",
        category: "Appearance",
        title: "Code font",
        desc: "Name of an installed fixed-width font for code and the terminal. Empty uses the default.",
        kind: Kind::Text {
            default: "",
            placeholder: "JetBrains Mono",
            multiline: false,
        },
    },
    // ---- Editor ----
    b("soft_wrap", "Editor", "Soft wrap", "Wrap long lines instead of scrolling sideways. Not used on files over 2,000 lines (it would freeze the editor).", false),
    b("line_numbers", "Editor", "Line numbers", "Show the line number gutter.", true),
    n("editor_font_size", "Editor", "Font size", "Text size of the code. Ctrl+mouse wheel over the code changes it too, Ctrl+0 resets it.", 13, 8, 32, 1, "px"),
    n("line_height", "Editor", "Line spacing", "Height of a line of code, compared to its text size.", 150, 110, 220, 5, "%"),
    b("ligatures", "Editor", "Ligatures", "Draws pairs such as -> and != as one sign, in code and the terminal, if the code font has them.", true),
    n("tab_size", "Editor", "Tab size", "Columns per indent level.", 4, 1, 8, 1, "columns"),
    b("insert_spaces", "Editor", "Indent with spaces", "Insert spaces when you press Tab. Turn off to insert tab characters.", true),
    b("file_indent", "Editor", "Follow each file's own style", "Use the indentation a project's .editorconfig asks for, or else what the file already has. Tab size and Indent with spaces are for files that show neither. The .editorconfig also decides about trailing whitespace and the final newline.", true),
    b("indent_guides", "Editor", "Indent guides", "Draw vertical lines at each indent level.", true),
    b("show_whitespace", "Editor", "Show whitespace", "Mark spaces and tabs.", false),
    b("code_folding", "Editor", "Code folding", "Let blocks be collapsed from the gutter.", true),
    b("auto_close_brackets", "Editor", "Close brackets and quotes automatically", "Typing ( [ { or a quote also inserts its partner.", true),
    b("smart_indent", "Editor", "Smart indent", "Keep the indentation of the previous line, and indent after an opening bracket.", true),
    b("lsp_enabled", "Editor", "Language servers", "Use language servers (rust-analyzer, clangd, pyright, typescript-language-server, gopls and others), installed on the Extensions page or found on this computer, for problems, completion, hover, go to definition, references, rename, quick fixes and parameter hints. Local folders only.", true),
    b("parameter_hints", "Editor", "Parameter hints while typing", "Show what a function takes when you type its opening bracket (needs a language server). When off, Ctrl+Shift+Space still shows them.", true),
    b("git_blame", "Editor", "Git blame", "Show in the status bar who last changed the line the cursor is on, and in which commit; click it to see the commit. Files on this computer only.", false),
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
    n("terminal_line_height", "Terminal", "Line spacing", "Height of a line, compared to its text size.", 145, 100, 200, 5, "%"),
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
    b("chat_times", "Chat and agent", "Show times in the chat", "When each message was written, and a line where a new day begins. Point at a time for the date.", true),
    b("reply_costs", "Chat and agent", "Show what a reply took", "The time and the tokens written, next to the name above each reply. Point at it for the details.", true),
    n("chat_font_size", "Chat and agent", "Chat font size", "Text size of the conversation.", 14, 11, 22, 1, "px"),
    Def {
        key: "chat_style",
        category: "Chat and agent",
        title: "Message style",
        desc: "Put your own messages in a bubble, the replies too, or none of them.",
        kind: Kind::Choice {
            default: "mine",
            options: &[("mine", "My messages in bubbles"), ("both", "All in bubbles"), ("flat", "Flat")],
        },
    },
    Def {
        key: "chat_width",
        category: "Chat and agent",
        title: "Conversation width",
        desc: "How wide the messages and the message box get in the Agent view. The chat panel next to the editor always uses all of its width.",
        kind: Kind::Choice {
            default: "normal",
            options: &[("narrow", "Narrow"), ("normal", "Normal"), ("wide", "Wide"), ("full", "Full")],
        },
    },
    b("show_tool_calls", "Chat and agent", "Show tool calls", "List the files the agent read and the commands it ran in the conversation. Click one to see all of it.", true),
    b("code_previews", "Chat and agent", "Show code changes in the chat", "Shows the first changed lines of every file the agent edits, in color, instead of only its name. Needs \"Show tool calls\", and \"Keep what tools returned\" to stay after the reply.", false),
    b("keep_tool_output", "Chat and agent", "Keep what tools returned", "Stores the output of commands, the files the agent read and its thinking with the chat on this computer, so you can open them later too. The oldest go once it is more than 200 MB. Off keeps only one line per tool call.", true),
    b("keep_file_versions", "Chat and agent", "Keep earlier versions of files", "Stores what files held before and after each reply on this computer, so you can put them back to how they were at any message. The oldest go once it is more than 200 MB. Does not cover folders on a server.", true),
    b("agent_todos", "Chat and agent", "To-do list of the agent", "Lets Claude keep a to-do list for bigger tasks and shows it above the message box. It costs a few extra tokens per reply.", true),
    b("suggest_next", "Chat and agent", "Suggest what to write next", "After a reply, shows a next message in grey in the empty message box. Tab takes it, typing makes it go away. Only in chats on a Claude account: each reply then costs that account one more small request, to its Haiku model.", false),
    b("notify_replies", "Chat and agent", "Notify when a chat needs you", "Shows a system notification when a chat finishes, fails or waits for your OK while another window is in front. It shows the chat's name, not the reply. Click it to go to the chat.", true),
    b("notify_sound", "Chat and agent", "Sound with the notification", "Also plays the system's alert sound.", false),
    Def {
        key: "new_chat_mode",
        category: "Chat and agent",
        title: "New chats start in",
        desc: "Ask only reads and answers. Plan writes a plan you can change before it is carried out. Edit changes files. Each chat can be switched below its message box.",
        kind: Kind::Choice {
            default: "edit",
            options: &[("ask", "Ask"), ("plan", "Plan"), ("edit", "Edit")],
        },
    },
    b("allow_edits", "Chat and agent", "Agent may edit files", "Lets the agent create and change files in the open folder without asking, in chats in Edit mode. Same as the toggle in the title bar.", true),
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
    b("assistant_remember", "Chat and agent", "Assistant remembers what worked", "When you ask the assistant on screen for something it did before, in the same words, it does the same steps at once, without Claude. If the screen looks different, Claude takes over. What sends, deletes or pays is never repeated this way. The steps, with what was typed in them, stay on this computer; switching this off forgets them.", true),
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
    n("sshfs_cache_seconds", "Remote", "Folder cache for the AI", "For Cursor, OpenAI and the assistant on screen, which work in a mount of the server's folder: how long it caches listings. Lower is fresher, higher is faster. Claude works on the server itself and does not need it.", 5, 0, 60, 1, "s"),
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

pub const TOOLS_KEY: &str = "agent_allowed_tools";

/// The usable tool patterns in the stored text.
pub fn tool_list(stored: Option<String>) -> Vec<String> {
    let text = stored.unwrap_or_default();
    text.lines()
        .filter(|l| validate_tool(l).is_ok() && !agents::is_removal_rule(of_server(l).1))
        .map(str::to_owned)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Settings {
    values: HashMap<String, String>,
    /// Tool patterns Claude may use without asking (`--allowedTools`); edited as a list.
    pub allowed_tools: Vec<String>,
    /// That list as it was last read or saved, to know what was changed here.
    stored_tools: Vec<String>,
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
        s.allowed_tools = tool_list(db.get_setting(TOOLS_KEY).ok().flatten());
        s.stored_tools = s.allowed_tools.clone();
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

    pub fn save_tools(&mut self, db: &Db) {
        self.change_tools(db, |_| {});
    }

    /// Saves the tool list after one more change. Other windows have a copy of their own: what
    /// they added or took away since stays that way.
    pub fn change_tools(&mut self, db: &Db, change: impl Fn(&mut Vec<String>)) {
        let mut list = self.allowed_tools.clone();
        let saved = db.update_setting(TOOLS_KEY, |stored| {
            list = tool_list(stored);
            list.retain(|t| self.allowed_tools.contains(t) || !self.stored_tools.contains(t));
            for t in &self.allowed_tools {
                if !self.stored_tools.contains(t) && !list.contains(t) {
                    list.push(t.clone());
                }
            }
            change(&mut list);
            (Some(list.join("\n")), ())
        });
        if saved.is_ok() {
            self.stored_tools = list.clone();
            self.allowed_tools = list;
        } else {
            change(&mut self.allowed_tools);
        }
    }

    /// Adds a tool pattern (no duplicates). Returns an error message if it is not valid.
    pub fn add_tool(&mut self, pattern: &str) -> Result<(), String> {
        let p = pattern.trim();
        validate_tool(p).map_err(str::to_owned)?;
        if agents::is_removal_rule(of_server(p).1) {
            return Err("Commands that delete things are always asked about, so they cannot be allowed in advance.".into());
        }
        if !self.allowed_tools.iter().any(|t| t == p) {
            self.allowed_tools.push(p.to_owned());
        }
        Ok(())
    }

    /// The patterns that count on this computer, or on a server (`user@host`).
    pub fn tools_for<'a>(&'a self, server: Option<&'a str>) -> impl Iterator<Item = &'a str> {
        let all = self.allowed_tools.iter().map(|t| of_server(t));
        all.filter(move |(on, _)| *on == server).map(|(_, t)| t)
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

/// Takes a pattern that counts on one server only, `user@host Bash(make:*)`, apart.
pub fn of_server(p: &str) -> (Option<&str>, &str) {
    match p.split_once(' ') {
        Some((host, rest)) if !host.contains('(') && !rest.starts_with(['(', ' ']) => {
            (Some(host), rest)
        }
        _ => (None, p),
    }
}

/// A tool pattern as the Claude CLI takes it: `Name` or `Name(rule)`, with a server before it if it
/// counts only there. Anything that could be read as a command-line flag or spans lines is rejected.
pub fn validate_tool(p: &str) -> Result<(), &'static str> {
    let (host, p) = of_server(p);
    if host.is_some_and(|h| h.is_empty() || h.starts_with('-') || h.len() > 200) {
        return Err("Before the space goes the server, for example me@server Bash(make:*).");
    }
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
    fn windows_keep_each_others_tools() {
        let db = Db::open_in_memory().unwrap();
        db.set_setting(TOOLS_KEY, "Read\nmcp__pane-a").unwrap();
        let (mut one, mut two) = (Settings::load(&db), Settings::load(&db));
        one.change_tools(&db, |list| list.retain(|t| t != "mcp__pane-a"));
        // Still in the copy of the other window, which adds something else.
        two.add_tool("WebFetch").unwrap();
        two.save_tools(&db);
        assert_eq!(two.allowed_tools, ["Read", "WebFetch"]);
        assert_eq!(Settings::load(&db).allowed_tools, two.allowed_tools);
        // One that is only in the database is taken away too.
        one.change_tools(&db, |list| list.retain(|t| t != "WebFetch"));
        two.save_tools(&db);
        assert_eq!(two.allowed_tools, ["Read"]);
        assert_eq!(Settings::load(&db).allowed_tools, ["Read"]);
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
            "-x Bash",
            "me@box --bad",
        ] {
            assert!(validate_tool(bad).is_err(), "{bad:?}");
        }
    }

    #[core::prelude::v1::test]
    fn a_permission_counts_only_where_it_was_given() {
        let mut s = Settings::default();
        s.add_tool("Bash(git push:*)").unwrap();
        s.add_tool("me@box:22 Bash(npm test:*)").unwrap();
        assert!(s.add_tool("me@box:22 Bash(rm:*)").is_err());
        let on = |h| s.tools_for(h).collect::<Vec<_>>();
        assert_eq!(on(None), ["Bash(git push:*)"]);
        assert_eq!(on(Some("me@box:22")), ["Bash(npm test:*)"]);
        assert!(on(Some("me@other")).is_empty());
        let stored = "me@box:22 Bash(npm test:*)\nme@box Bash(rm:*)";
        assert_eq!(tool_list(Some(stored.into())).len(), 1);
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
