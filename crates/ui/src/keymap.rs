//! Keyboard shortcuts: the commands that can have one, their defaults, the user's changes
//! (saved as JSON in the `keybindings` setting), and turning them into gpui key bindings.
//!
//! Shortcuts are written the way gpui parses them: `ctrl-shift-p`, `f2`, `alt-enter`, and
//! `secondary-s` for "Ctrl on Linux/Windows, Cmd on macOS". A chord is two of them separated
//! by a space (`ctrl-k ctrl-s`). An empty string means "no shortcut".
//!
//! Commands of extensions can have shortcuts too, and may suggest one. A suggestion is only
//! used while nothing else has those keys; what the user sets counts like any other change.
use crate::workbench as wb;
use gpui_kit::{
    actions, Action, App, Global, KeyBinding, KeyBindingContextPredicate, Keystroke, NoAction,
    OperatingSystem,
};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

/// Where the shortcuts of extensions work.
const EXTENSION_KEYS: &str = "Workbench && !Terminal && !PaneCanvas";

/// The settings key the user's changes are saved under.
pub const SETTING: &str = "keybindings";

/// A command that can be given a shortcut.
pub struct Command {
    /// Stable id, used in the saved settings.
    pub id: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    /// The shortcut out of the box ("" = none).
    pub default: &'static str,
    /// Inside the terminal the key goes to the shell instead (e.g. Ctrl+W deletes a word there).
    pub terminal_passthrough: bool,
    pub action: fn() -> Box<dyn Action>,
}

macro_rules! cmd {
    ($id:literal, $title:literal, $cat:literal, $default:literal, $pass:literal, $action:expr) => {
        Command {
            id: $id,
            title: $title,
            category: $cat,
            default: $default,
            terminal_passthrough: $pass,
            action: || Box::new($action),
        }
    };
}

/// Commands that work only while a terminal has the focus. They may share a shortcut with others.
const TERMINAL: &str = "Terminal";

/// Categories in the order the settings page shows them.
pub const CATEGORIES: &[&str] = &[
    "General",
    "Files",
    "Search",
    "Editor",
    "View",
    TERMINAL,
    "Chat",
    "Git and remote",
];

pub static COMMANDS: &[Command] = &[
    cmd!(
        "palette",
        "Command palette",
        "General",
        "secondary-shift-p",
        false,
        wb::TogglePalette
    ),
    cmd!(
        "settings",
        "Open settings",
        "General",
        "secondary-,",
        false,
        wb::ShowSettings
    ),
    cmd!(
        "accounts",
        "Accounts",
        "General",
        "",
        false,
        wb::ShowAccounts
    ),
    cmd!("skills", "Skills", "General", "", false, wb::ShowSkills),
    cmd!(
        "extensions",
        "Extensions",
        "General",
        "",
        false,
        wb::ShowExtensions
    ),
    cmd!(
        "attempts",
        "Attempts: one task on several accounts",
        "General",
        "",
        false,
        wb::ShowAttempts
    ),
    cmd!(
        "ext_command",
        "Run extension command",
        "General",
        "",
        false,
        wb::PickExtCommand
    ),
    cmd!("save", "Save file", "Files", "secondary-s", true, wb::Save),
    cmd!(
        "save_as",
        "Save file as",
        "Files",
        "secondary-shift-s",
        true,
        wb::SaveAs
    ),
    cmd!(
        "new_untitled",
        "New untitled file",
        "Files",
        "secondary-n",
        true,
        wb::NewUntitledFile
    ),
    cmd!(
        "close_tab",
        "Close tab",
        "Files",
        "secondary-w",
        true,
        wb::CloseTab
    ),
    cmd!(
        "reopen_closed_tab",
        "Reopen closed tab",
        "Files",
        "secondary-shift-t",
        false,
        wb::ReopenClosedTab
    ),
    cmd!(
        "close_other_tabs",
        "Close other tabs",
        "Files",
        "",
        false,
        wb::CloseOtherTabs
    ),
    cmd!(
        "close_saved_tabs",
        "Close saved tabs",
        "Files",
        "",
        false,
        wb::CloseSavedTabs
    ),
    cmd!(
        "close_all_tabs",
        "Close all tabs",
        "Files",
        "",
        false,
        wb::CloseAllTabs
    ),
    cmd!(
        "open_folder",
        "Open folder",
        "Files",
        "secondary-o",
        true,
        wb::OpenFolder
    ),
    cmd!(
        "open_folder_new_window",
        "Open folder in new window",
        "Files",
        "",
        false,
        wb::OpenFolderInNewWindow
    ),
    cmd!("open_file", "Open file", "Files", "", false, wb::OpenFile),
    cmd!(
        "new_window",
        "New window",
        "General",
        "secondary-shift-n",
        false,
        wb::NewWindow
    ),
    cmd!(
        "close_folder",
        "Close folder",
        "Files",
        "",
        false,
        wb::CloseFolder
    ),
    cmd!(
        "quick_open",
        "Go to file",
        "Files",
        "secondary-p",
        true,
        wb::QuickOpen
    ),
    cmd!("new_file", "New file", "Files", "", false, wb::NewFile),
    cmd!(
        "new_folder",
        "New folder",
        "Files",
        "",
        false,
        wb::NewFolder
    ),
    cmd!(
        "rename",
        "Rename selected",
        "Files",
        "f2",
        false,
        wb::RenameEntry
    ),
    cmd!(
        "delete",
        "Delete selected",
        "Files",
        "",
        false,
        wb::DeleteEntry
    ),
    cmd!(
        "remote_trash",
        "Trash on the server",
        "Files",
        "",
        false,
        wb::ShowRemoteTrash
    ),
    cmd!(
        "find_in_files",
        "Find in files",
        "Search",
        "secondary-shift-f",
        true,
        wb::FindInFiles
    ),
    cmd!(
        "go_to_line",
        "Go to line",
        "Editor",
        "ctrl-g",
        true,
        wb::GoToLine
    ),
    cmd!(
        "format_document",
        "Format document",
        "Editor",
        "shift-alt-f",
        false,
        wb::FormatDocument
    ),
    cmd!(
        "go_to_definition",
        "Go to definition",
        "Editor",
        "f12",
        false,
        gpui_kit::component::input::GoToDefinition
    ),
    cmd!(
        "git_blame",
        "Git blame on or off",
        "Editor",
        "",
        false,
        wb::ToggleBlame
    ),
    cmd!(
        "file_outline",
        "Outline of this file",
        "Search",
        "secondary-shift-o",
        false,
        wb::FileOutline
    ),
    cmd!(
        "find_symbol",
        "Find a name in the project",
        "Search",
        "secondary-t",
        true,
        wb::FindSymbol
    ),
    cmd!(
        "find_references",
        "Find references",
        "Editor",
        "shift-f12",
        false,
        wb::FindReferences
    ),
    cmd!(
        "rename_symbol",
        "Rename symbol (F2 in the editor does this too)",
        "Editor",
        "",
        false,
        wb::RenameSymbol
    ),
    cmd!(
        "show_hover",
        "Show hover information",
        "Editor",
        "secondary-k secondary-i",
        false,
        gpui_kit::component::input::ShowHover
    ),
    cmd!(
        "show_completions",
        "Show completions",
        "Editor",
        "ctrl-space",
        false,
        gpui_kit::component::input::ShowCompletions
    ),
    cmd!(
        "quick_fix",
        "Quick fix",
        "Editor",
        "secondary-.",
        false,
        gpui_kit::component::input::ToggleCodeActions
    ),
    cmd!(
        "parameter_hints",
        "Show parameter hints",
        "Editor",
        "secondary-shift-space",
        false,
        wb::ParameterHints
    ),
    cmd!(
        "show_problems",
        "Show problems",
        "View",
        "secondary-shift-m",
        false,
        wb::ShowProblems
    ),
    cmd!(
        "toggle_comment",
        "Toggle line comment",
        "Editor",
        "secondary-/",
        false,
        wb::ToggleComment
    ),
    cmd!(
        "duplicate_line_down",
        "Duplicate line down",
        "Editor",
        "secondary-shift-d",
        false,
        wb::DuplicateLineDown
    ),
    cmd!(
        "duplicate_line_up",
        "Duplicate line up",
        "Editor",
        "",
        false,
        wb::DuplicateLineUp
    ),
    cmd!(
        "move_line_up",
        "Move line up",
        "Editor",
        "alt-up",
        false,
        wb::MoveLineUp
    ),
    cmd!(
        "move_line_down",
        "Move line down",
        "Editor",
        "alt-down",
        false,
        wb::MoveLineDown
    ),
    cmd!(
        "delete_line",
        "Delete line",
        "Editor",
        "secondary-shift-k",
        false,
        wb::DeleteLine
    ),
    cmd!(
        "select_next_match",
        "Add next match to selection",
        "Editor",
        "secondary-d",
        false,
        wb::SelectNextMatch
    ),
    cmd!(
        "select_all_matches",
        "Select all matches",
        "Editor",
        "secondary-shift-l",
        false,
        wb::SelectAllMatches
    ),
    cmd!(
        "split_editor",
        "Split editor",
        "View",
        "secondary-\\",
        false,
        wb::SplitEditor
    ),
    cmd!(
        "markdown_preview",
        "Markdown preview",
        "View",
        "secondary-shift-v",
        false,
        wb::ToggleMarkdownPreview
    ),
    cmd!(
        "toggle_terminal",
        "Toggle terminal",
        "View",
        "secondary-`",
        false,
        wb::ToggleTerminal
    ),
    cmd!(
        "zoom_in",
        "Zoom in (code)",
        "View",
        "secondary-=",
        false,
        wb::ZoomIn
    ),
    cmd!(
        "zoom_out",
        "Zoom out (code)",
        "View",
        "secondary--",
        false,
        wb::ZoomOut
    ),
    cmd!(
        "zoom_reset",
        "Reset zoom (code)",
        "View",
        "secondary-0",
        false,
        wb::ZoomReset
    ),
    cmd!(
        "new_terminal",
        "New terminal shell",
        "View",
        "",
        false,
        wb::NewTerminal
    ),
    cmd!(
        "terminal_paste",
        "Paste in terminal",
        "Terminal",
        "secondary-v",
        false,
        wb::PasteInTerminal
    ),
    cmd!(
        "toggle_zen",
        "Toggle Zen mode",
        "View",
        "f11",
        false,
        wb::ToggleZen
    ),
    cmd!(
        "toggle_pane",
        "Show or hide the program pane",
        "View",
        "",
        false,
        wb::TogglePane
    ),
    cmd!(
        "toggle_rail",
        "Show or hide the left bar",
        "View",
        "",
        false,
        wb::ToggleRail
    ),
    cmd!(
        "toggle_agent_view",
        "Switch between editor and agent view",
        "View",
        "secondary-e",
        true,
        wb::ToggleAgentView
    ),
    cmd!(
        "toggle_chat",
        "Toggle chat panel",
        "View",
        "",
        false,
        wb::ToggleChatPane
    ),
    cmd!(
        "show_files",
        "Show file tree",
        "View",
        "",
        false,
        wb::ShowFiles
    ),
    cmd!(
        "show_chats",
        "Show chat list",
        "View",
        "",
        false,
        wb::ShowChats
    ),
    cmd!("new_chat", "New chat", "Chat", "", false, wb::NewChatAction),
    cmd!(
        "add_to_chat",
        "Write to the chat (with the selected code)",
        "Chat",
        "secondary-l",
        true,
        wb::AddToChat
    ),
    cmd!(
        "find_in_chat",
        "Search in the chat",
        "Chat",
        "secondary-f",
        true,
        wb::FindInChat
    ),
    cmd!(
        "previous_own_message",
        "Go to your previous message",
        "Chat",
        "alt-pageup",
        false,
        wb::PreviousOwnMessage
    ),
    cmd!(
        "next_own_message",
        "Go to your next message",
        "Chat",
        "alt-pagedown",
        false,
        wb::NextOwnMessage
    ),
    cmd!(
        "end_of_chat",
        "Go to the end of the chat",
        "Chat",
        "",
        false,
        wb::EndOfChat
    ),
    cmd!(
        "read_chat",
        "Read the chat with the keyboard",
        "Chat",
        "secondary-j",
        true,
        wb::ReadChat
    ),
    cmd!(
        "go_to_chat",
        "Go to a chat",
        "Chat",
        "secondary-shift-j",
        false,
        wb::GoToChat
    ),
    cmd!(
        "search_chats",
        "Search all chats",
        "Chat",
        "secondary-shift-h",
        false,
        wb::SearchChats
    ),
    cmd!(
        "chat_options",
        "This chat: pin, tags, archive, rename",
        "Chat",
        "",
        false,
        wb::ChatOptions
    ),
    cmd!(
        "answer_agent",
        "Answer the agent",
        "Chat",
        "secondary-shift-a",
        false,
        wb::AnswerAgent
    ),
    cmd!(
        "summarize_chat",
        "Summarize this chat and continue",
        "Chat",
        "",
        false,
        wb::SummarizeChat
    ),
    cmd!(
        "second_opinion",
        "Second opinion on the last reply",
        "Chat",
        "",
        false,
        wb::SecondOpinion
    ),
    cmd!(
        "stop_reply",
        "Stop the reply",
        "Chat",
        "",
        false,
        wb::StopReply
    ),
    cmd!(
        "pick_account",
        "Choose the account for this chat",
        "Chat",
        "",
        false,
        wb::PickAccount
    ),
    cmd!(
        "pick_mode",
        "Choose Ask, Plan or Edit",
        "Chat",
        "secondary-shift-e",
        false,
        wb::PickMode
    ),
    cmd!(
        "pick_model",
        "Choose the model",
        "Chat",
        "",
        false,
        wb::PickModel
    ),
    cmd!(
        "pick_effort",
        "Choose the effort",
        "Chat",
        "",
        false,
        wb::PickEffort
    ),
    cmd!(
        "changed_files",
        "Files the agent changed",
        "Chat",
        "",
        false,
        wb::ChangedFiles
    ),
    cmd!(
        "bookmarks",
        "Bookmarks",
        "Chat",
        "secondary-shift-b",
        false,
        wb::ShowBookmarks
    ),
    cmd!(
        "fix_with_ai",
        "Fix the problem at the cursor with AI",
        "Chat",
        "",
        false,
        wb::FixWithAi
    ),
    cmd!(
        "microphone",
        "Speak a message (start and stop)",
        "Chat",
        "",
        false,
        wb::ToggleMicrophone
    ),
    cmd!(
        "assistant",
        "Show or close the assistant on screen",
        "Chat",
        "",
        false,
        wb::ToggleAssistant
    ),
    cmd!(
        "assistant_talk",
        "Talk to the assistant, or stop it",
        "Chat",
        "",
        false,
        wb::TalkToAssistant
    ),
    cmd!(
        "next_chat",
        "Next chat",
        "Chat",
        "ctrl-tab",
        false,
        wb::NextChat
    ),
    cmd!(
        "previous_chat",
        "Previous chat",
        "Chat",
        "ctrl-shift-tab",
        false,
        wb::PreviousChat
    ),
    cmd!(
        "close_chat",
        "Close chat tab",
        "Chat",
        "",
        false,
        wb::CloseChatTab
    ),
    cmd!(
        "toggle_edits",
        "Toggle agent edits",
        "Chat",
        "",
        false,
        wb::ToggleEdits
    ),
    cmd!(
        "clone",
        "Clone repository",
        "Git and remote",
        "",
        false,
        wb::CloneRepository
    ),
    cmd!(
        "remote_hosts",
        "Remote hosts (SSH)",
        "Git and remote",
        "",
        false,
        wb::ShowHosts
    ),
    cmd!(
        "disconnect",
        "Disconnect from server",
        "Git and remote",
        "",
        false,
        wb::DisconnectRemote
    ),
];

pub fn command(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.id == id)
}

// Moves the keyboard from a canvas back to where it was. Fixed, so that there is always a way out.
actions!(panes, [LeaveCanvas]);

/// Runs an extension's command (`<extension id>.<name>`).
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = workbench, no_json)]
pub struct RunExtCommand {
    pub id: String,
}

/// A command of a loaded extension.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtKey {
    pub id: String,
    pub title: String,
    pub ext_name: String,
    /// The shortcut its manifest suggests ("" = none).
    pub default: String,
}

/// The shortcut of an extension's command, and who has those keys instead if it is not live.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtShortcut {
    pub keys: String,
    pub taken_by: Option<String>,
}

/// Extension command ids are `publisher.name.command`; the app's own have no dot.
fn is_ext_command(id: &str) -> bool {
    id.matches('.').count() >= 2
}

/// The user's changes on top of the defaults: command id -> shortcut ("" = removed).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Keymap {
    overrides: BTreeMap<String, String>,
    /// Commands of the loaded extensions; the first ones win when two suggest the same keys.
    ext: Vec<ExtKey>,
    /// Keys the editor, text boxes and lists use themselves, as canonical steps.
    reserved: Vec<Vec<String>>,
}

impl Keymap {
    /// Reads saved changes. Unknown commands and shortcuts that no longer parse are dropped.
    pub fn from_json(text: &str) -> Self {
        let mut map = Keymap::default();
        if let Ok(serde_json::Value::Object(o)) = serde_json::from_str(text) {
            for (id, v) in o {
                // Changes for an extension that is switched off are kept for later.
                let known = command(&id).is_some() || is_ext_command(&id);
                if let (true, Some(keys)) = (known, v.as_str()) {
                    if keys.is_empty() || validate(keys).is_ok() {
                        map.overrides.insert(id, normalize(keys));
                    }
                }
            }
        }
        map
    }

    pub fn to_json(&self) -> String {
        serde_json::Value::Object(
            self.overrides
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect(),
        )
        .to_string()
    }

    /// The shortcut in effect for a command ("" = none).
    pub fn get(&self, id: &str) -> String {
        match self.overrides.get(id) {
            Some(k) => k.clone(),
            None => self.default_of(id).unwrap_or_default().to_string(),
        }
    }

    fn default_of(&self, id: &str) -> Option<&str> {
        match command(id) {
            Some(c) => Some(c.default),
            None => self
                .ext
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.default.as_str()),
        }
    }

    /// The commands of the loaded extensions.
    pub fn ext_commands(&self) -> &[ExtKey] {
        &self.ext
    }

    /// Replaces the extensions' commands. `reserved` comes from [`reserved`].
    pub fn set_ext(&mut self, ext: Vec<ExtKey>, reserved: Vec<Vec<String>>) {
        self.ext = ext;
        self.reserved = reserved;
    }

    /// The same with other extension commands, to see what an install would change.
    pub fn preview_ext(&mut self, ext: Vec<ExtKey>) {
        self.ext = ext;
    }

    /// Drops the user's changes for a removed extension.
    pub fn forget_ext(&mut self, ext_id: &str) {
        let prefix = format!("{ext_id}.");
        self.overrides.retain(|id, _| !id.starts_with(&prefix));
    }

    /// What the shortcut of every extension command comes to. The app's own commands always
    /// win, then what the user set for an extension, then what extensions suggest. A
    /// suggestion also yields when it is the start of a longer shortcut or the other way
    /// around, because the shorter one would then stop working or wait for a second key.
    pub fn ext_shortcuts(&self) -> HashMap<String, ExtShortcut> {
        let mut used: Vec<(Vec<String>, String)> = COMMANDS
            .iter()
            .filter(|c| c.category != TERMINAL)
            .map(|c| (steps(&self.get(c.id)), c.title.to_string()))
            .filter(|(s, _)| !s.is_empty())
            .collect();
        let mut out = HashMap::new();
        for suggested in [false, true] {
            for c in &self.ext {
                if self.is_default(&c.id) != suggested {
                    continue;
                }
                let keys = self.get(&c.id);
                if keys.is_empty() || validate(&keys).is_err() {
                    out.insert(c.id.clone(), ExtShortcut::default());
                    continue;
                }
                let mine = steps(&keys);
                let clash = |s: &[String]| {
                    if suggested {
                        s.iter().zip(&mine).all(|(a, b)| a == b)
                    } else {
                        s == mine
                    }
                };
                let taken_by = used
                    .iter()
                    .find(|(s, _)| clash(s))
                    .map(|(_, title)| title.clone())
                    .or_else(|| {
                        (suggested && self.reserved.iter().any(|s| clash(s)))
                            .then(|| "text boxes and lists".to_string())
                    });
                if taken_by.is_none() {
                    used.push((mine, c.title.clone()));
                }
                out.insert(c.id.clone(), ExtShortcut { keys, taken_by });
            }
        }
        out
    }

    pub fn is_default(&self, id: &str) -> bool {
        !self.overrides.contains_key(id)
    }

    pub fn reset(&mut self, id: &str) {
        self.overrides.remove(id);
    }

    pub fn reset_all(&mut self) {
        self.overrides.clear();
    }

    /// Gives `id` the shortcut `keys` ("" removes it). Any other command that had the same
    /// shortcut loses it, so one key never means two things in one place; their titles are returned.
    pub fn set(&mut self, id: &str, keys: &str) -> Result<Vec<String>, String> {
        if self.default_of(id).is_none() {
            return Err("Unknown command.".into());
        }
        let keys = normalize(keys);
        if !keys.is_empty() {
            validate(&keys)?;
        }
        let mut taken_from = Vec::new();
        let live = self.ext_shortcuts();
        let in_terminal = |id: &str| command(id).is_some_and(|c| c.category == TERMINAL);
        let mine = in_terminal(id);
        if !keys.is_empty() {
            let rivals = COMMANDS
                .iter()
                .filter(|c| c.id != id && in_terminal(c.id) == mine);
            for c in rivals {
                if same_keys(&self.get(c.id), &keys) {
                    self.store(c.id, String::new());
                    taken_from.push(c.title.to_string());
                }
            }
            // A suggestion loses the keys by itself; only a shortcut the user set is cleared.
            for c in self.ext.clone().iter().filter(|c| c.id != id && !mine) {
                if same_keys(&self.get(&c.id), &keys) {
                    if !self.is_default(&c.id) {
                        self.store(&c.id, String::new());
                    }
                    if live.get(&c.id).is_some_and(|s| s.taken_by.is_none()) {
                        taken_from.push(c.title.clone());
                    }
                }
            }
        }
        self.store(id, keys);
        Ok(taken_from)
    }

    /// Saves a value, dropping the override when it equals the default.
    fn store(&mut self, id: &str, keys: String) {
        let default = self.default_of(id).unwrap_or_default();
        if same_keys(default, &keys) || (default.is_empty() && keys.is_empty()) {
            self.overrides.remove(id);
        } else {
            self.overrides.insert(id.to_string(), keys);
        }
    }

    /// The gpui bindings for the workbench, plus the terminal keys that belong to the shell.
    pub fn bindings(&self, cx: &App) -> Vec<KeyBinding> {
        let workbench = KeyBindingContextPredicate::parse("Workbench")
            .ok()
            .map(Rc::new);
        let terminal = KeyBindingContextPredicate::parse("Terminal")
            .ok()
            .map(Rc::new);
        // A pane that a program draws itself.
        let canvas = KeyBindingContextPredicate::parse("PaneCanvas")
            .ok()
            .map(Rc::new);
        // Editor commands work only while a code editor has the focus (so Ctrl+D still
        // reaches a shell, and the chat box keeps its own keys).
        let editor = KeyBindingContextPredicate::parse("Input && mode == editor")
            .ok()
            .map(Rc::new);
        let load =
            |keys: &str, action: Box<dyn Action>, ctx: &Option<Rc<KeyBindingContextPredicate>>| {
                KeyBinding::load(keys, action, ctx.clone(), false, None, cx).ok()
            };
        let mut out = Vec::new();
        for c in COMMANDS {
            let keys = self.get(c.id);
            if keys.is_empty() || c.category == TERMINAL {
                continue;
            }
            let ctx = if c.category == "Editor" && c.id != "go_to_line" {
                &editor
            } else {
                &workbench
            };
            out.extend(load(&keys, (c.action)(), ctx));
        }
        for keys in self.kept_for_terminal() {
            out.extend(load(&keys, Box::new(NoAction), &terminal));
        }
        // After the ones above, because the last binding for a key wins.
        for c in COMMANDS.iter().filter(|c| c.category == TERMINAL) {
            out.extend(load(&self.get(c.id), (c.action)(), &terminal));
        }
        // In a terminal every key an extension wants goes to the shell, in a canvas to its program.
        let outside_terminal = KeyBindingContextPredicate::parse(EXTENSION_KEYS)
            .ok()
            .map(Rc::new);
        for (id, s) in self.ext_shortcuts() {
            if !s.keys.is_empty() && s.taken_by.is_none() {
                let run = Box::new(RunExtCommand { id });
                out.extend(load(&s.keys, run, &outside_terminal));
            }
        }
        for keys in self.kept_for_canvas() {
            out.extend(load(&keys, Box::new(NoAction), &canvas));
        }
        out.extend(load("shift-escape", Box::new(LeaveCanvas), &canvas));
        out
    }

    /// Keys that run none of our commands while a terminal has the focus.
    fn kept_for_terminal(&self) -> Vec<String> {
        self.for_shell()
            .chain(TERMINAL_KEYS.iter().map(|k| k.to_string()))
            .collect()
    }

    /// The same for a pane that a program draws itself.
    fn kept_for_canvas(&self) -> Vec<String> {
        // The library copies selected text with the last one wherever the focus is.
        self.for_shell()
            .chain(["tab", "shift-tab", "secondary-c"].map(resolve))
            .collect()
    }

    /// The shell gets Ctrl+key itself (Cmd shortcuts on macOS do not collide).
    fn for_shell(&self) -> impl Iterator<Item = String> + '_ {
        COMMANDS
            .iter()
            .filter(|c| c.terminal_passthrough)
            .map(|c| self.get(c.id))
            .filter(|keys| resolve(keys).starts_with("ctrl-"))
    }
}

/// What the terminal does itself (`on_terminal_key`), whatever else these keys are for.
const TERMINAL_KEYS: &[&str] = &[
    "tab",
    "shift-tab",
    "ctrl-shift-c",
    "ctrl-shift-v",
    "ctrl-insert",
    "shift-insert",
    "ctrl-shift-f",
    "ctrl-shift-t",
    "ctrl-shift-w",
    "ctrl-pageup",
    "ctrl-pagedown",
    #[cfg(target_os = "macos")]
    "cmd-c",
];

/// The library's own bindings (editor, inputs, lists), captured before ours are added, so a
/// change can rebuild the keymap without losing them.
struct BaseBindings(Vec<KeyBinding>);
impl Global for BaseBindings {}

/// Replaces the app's shortcuts with `keymap`. The first call remembers the bindings that are
/// already there (gpui-component's), later calls put those back before adding ours.
pub fn install(keymap: &Keymap, cx: &mut App) {
    if !cx.has_global::<BaseBindings>() {
        let base: Vec<KeyBinding> = cx.key_bindings().borrow().bindings().cloned().collect();
        cx.set_global(BaseBindings(base));
    }
    let base = cx.global::<BaseBindings>().0.clone();
    let ours = keymap.bindings(cx);
    cx.clear_key_bindings();
    cx.bind_keys(base);
    cx.bind_keys(ours);
}

/// The keys of the library's own bindings (copy, undo, moving the cursor...).
pub fn reserved(cx: &App) -> Vec<Vec<String>> {
    cx.try_global::<BaseBindings>()
        .map(|b| {
            b.0.iter()
                .map(|b| {
                    b.keystrokes()
                        .iter()
                        .filter_map(|k| from_keystroke(k.inner()))
                        .collect()
                })
                .filter(|s: &Vec<String>| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Lower case, single spaces between the steps of a chord.
fn normalize(keys: &str) -> String {
    keys.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// `secondary-` written out for this platform.
fn resolve(keys: &str) -> String {
    let main = if cfg!(target_os = "macos") {
        "cmd-"
    } else {
        "ctrl-"
    };
    keys.replace("secondary-", main)
}

fn same_keys(a: &str, b: &str) -> bool {
    let a = steps(a);
    !a.is_empty() && a == steps(b)
}

/// The steps of a shortcut with the modifiers in one order and `secondary` written out, so
/// that the same keys always compare equal. Empty if it does not parse.
fn steps(keys: &str) -> Vec<String> {
    normalize(keys)
        .split(' ')
        .filter(|s| !s.is_empty())
        .map(|s| {
            Keystroke::parse_with_os(s, this_os())
                .ok()
                .and_then(|k| from_keystroke(&k))
        })
        .collect::<Option<_>>()
        .unwrap_or_default()
}

fn this_os() -> OperatingSystem {
    if cfg!(target_os = "macos") {
        OperatingSystem::Mac
    } else if cfg!(windows) {
        OperatingSystem::Windows
    } else {
        OperatingSystem::Linux
    }
}

/// Checks a shortcut: it must parse, and every step needs Ctrl, Alt or Cmd unless it is a
/// function key (a plain letter would stop that letter from being typed).
pub fn validate(keys: &str) -> Result<(), String> {
    let keys = normalize(keys);
    let steps: Vec<&str> = keys.split(' ').filter(|s| !s.is_empty()).collect();
    if steps.is_empty() || steps.len() > 2 {
        return Err("Use one shortcut, or two in a row.".into());
    }
    for step in steps {
        let resolved = resolve(step);
        let k = Keystroke::parse_with_os(&resolved, this_os())
            .map_err(|_| format!("“{step}” is not a key."))?;
        let m = k.modifiers;
        let fkey = k.key.len() > 1
            && k.key.starts_with('f')
            && k.key[1..].chars().all(|c| c.is_ascii_digit());
        if !(m.control || m.alt || m.platform || fkey) {
            return Err("Add Ctrl, Alt or Cmd (only F1–F24 work on their own).".into());
        }
    }
    Ok(())
}

/// The shortcut as gpui would write it, from a captured key press (`ctrl-shift-k`).
pub fn from_keystroke(k: &Keystroke) -> Option<String> {
    if matches!(
        k.key.as_str(),
        "shift" | "control" | "alt" | "platform" | "function" | "capslock" | ""
    ) {
        return None;
    }
    let m = k.modifiers;
    let mut s = String::new();
    for (on, name) in [
        (m.control, "ctrl-"),
        (m.alt, "alt-"),
        (m.shift, "shift-"),
        (m.platform, "cmd-"),
        (m.function, "fn-"),
    ] {
        if on {
            s.push_str(name);
        }
    }
    s.push_str(&k.key);
    Some(s)
}

/// The shortcut for people: `Ctrl+Shift+P`, `F2`, `Ctrl+K Ctrl+S` (⌘ for Cmd on macOS).
pub fn display(keys: &str) -> String {
    normalize(keys)
        .split(' ')
        .filter(|s| !s.is_empty())
        .map(|step| {
            resolve(step)
                .split('-')
                .filter(|p| !p.is_empty())
                .map(|p| match p {
                    "ctrl" => "Ctrl".to_string(),
                    "alt" => if cfg!(target_os = "macos") {
                        "⌥"
                    } else {
                        "Alt"
                    }
                    .to_string(),
                    "shift" => "Shift".to_string(),
                    "cmd" => if cfg!(target_os = "macos") {
                        "⌘"
                    } else {
                        "Super"
                    }
                    .to_string(),
                    "fn" => "Fn".to_string(),
                    "space" => "Space".to_string(),
                    "enter" => "Enter".to_string(),
                    "escape" => "Esc".to_string(),
                    "backspace" => "Backspace".to_string(),
                    "tab" => "Tab".to_string(),
                    "pageup" => "PageUp".to_string(),
                    "pagedown" => "PageDown".to_string(),
                    other if other.chars().count() == 1 => other.to_uppercase(),
                    other => {
                        let mut c = other.chars();
                        c.next()
                            .map(|f| f.to_uppercase().chain(c).collect())
                            .unwrap_or_default()
                    }
                })
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn editor_commands_match_the_code_editor_only() {
        let p = KeyBindingContextPredicate::parse("Input && mode == editor").unwrap();
        let ctx = |s: &str| gpui_kit::KeyContext::parse(s).unwrap();
        assert!(p.eval(&[ctx("Workbench"), ctx("Input mode=editor")]));
        assert!(!p.eval(&[ctx("Workbench"), ctx("Input")]));
        assert!(!p.eval(&[ctx("Workbench"), ctx("Terminal")]));
    }

    #[core::prelude::v1::test]
    fn registry_is_consistent_and_defaults_are_valid() {
        let mut ids = std::collections::HashSet::new();
        for c in COMMANDS {
            assert!(ids.insert(c.id), "duplicate id {}", c.id);
            assert!(!c.id.contains('.'), "{}: dots are for extensions", c.id);
            assert!(CATEGORIES.contains(&c.category), "{} category", c.id);
            if !c.default.is_empty() {
                validate(c.default).unwrap_or_else(|e| panic!("{}: {e}", c.id));
            }
        }
        // No two defaults collide.
        let defaults: Vec<_> = COMMANDS.iter().filter(|c| !c.default.is_empty()).collect();
        for (i, a) in defaults.iter().enumerate() {
            for b in &defaults[i + 1..] {
                assert!(!same_keys(a.default, b.default), "{} vs {}", a.id, b.id);
            }
        }
    }

    #[core::prelude::v1::test]
    fn changes_override_defaults_and_round_trip() {
        let mut k = Keymap::default();
        assert_eq!(k.get("save"), "secondary-s");
        assert!(k.set("save", "Ctrl-Alt-S").unwrap().is_empty());
        assert_eq!(k.get("save"), "ctrl-alt-s");
        assert!(!k.is_default("save"));
        k.set("new_chat", "").unwrap();
        assert!(k.is_default("new_chat"), "same as default is not stored");
        let back = Keymap::from_json(&k.to_json());
        assert_eq!(back, k);
        k.reset("save");
        assert!(k.is_default("save"));
    }

    #[core::prelude::v1::test]
    fn taking_a_used_shortcut_moves_it() {
        let mut k = Keymap::default();
        let moved = k.set("new_chat", "secondary-s").unwrap();
        assert_eq!(moved, ["Save file"]);
        assert_eq!(k.get("save"), "");
        assert_eq!(k.get("new_chat"), "secondary-s");
        // Written differently but the same key on this platform still counts.
        let main = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        let moved = k.set("toggle_chat", &format!("{main}-s")).unwrap();
        assert_eq!(moved, ["New chat"]);
    }

    /// A keymap with extension commands `t.ext.<name>` suggesting these keys.
    fn with_ext(list: &[(&str, &str)]) -> Keymap {
        let mut k = Keymap::default();
        let ext = list
            .iter()
            .map(|(name, keys)| ExtKey {
                id: format!("t.ext.{name}"),
                title: format!("Ext {name}"),
                ext_name: "Ext".into(),
                default: keys.to_string(),
            })
            .collect();
        k.set_ext(ext, vec![steps("ctrl-c"), steps("ctrl-alt-up")]);
        k
    }

    fn taken(k: &Keymap, name: &str) -> Option<String> {
        k.ext_shortcuts()[&format!("t.ext.{name}")].taken_by.clone()
    }

    #[core::prelude::v1::test]
    fn an_extension_never_takes_a_used_shortcut() {
        let k = with_ext(&[
            ("free", "ctrl-alt-j"),
            ("save", "secondary-s"),
            // The same keys as Format document (shift-alt-f), written differently.
            ("format", "alt-shift-f"),
            ("copy", "ctrl-c"),
            // Would make "Save file" wait for a second key.
            ("chord", "secondary-s ctrl-j"),
            // Would swallow the first step of "Show hover information".
            ("start", "secondary-k"),
            ("second", "alt-ctrl-j"),
            ("none", ""),
        ]);
        assert_eq!(taken(&k, "free"), None);
        assert_eq!(taken(&k, "save").as_deref(), Some("Save file"));
        assert_eq!(taken(&k, "format").as_deref(), Some("Format document"));
        assert_eq!(taken(&k, "copy").as_deref(), Some("text boxes and lists"));
        assert_eq!(taken(&k, "chord").as_deref(), Some("Save file"));
        assert_eq!(
            taken(&k, "start").as_deref(),
            Some("Show hover information")
        );
        assert_eq!(taken(&k, "second").as_deref(), Some("Ext free"));
        assert_eq!(k.ext_shortcuts()["t.ext.none"], ExtShortcut::default());
        assert_eq!(k.get("save"), "secondary-s", "the app's own is untouched");
    }

    #[core::prelude::v1::test]
    fn the_users_choice_beats_what_extensions_suggest() {
        // The user gives an app command the keys an extension suggests, and takes them back.
        let mut k = with_ext(&[("a", "ctrl-alt-j"), ("b", "ctrl-alt-l")]);
        assert_eq!(k.set("new_chat", "ctrl-alt-j").unwrap(), ["Ext a"]);
        assert_eq!(taken(&k, "a").as_deref(), Some("New chat"));
        assert!(k.is_default("t.ext.a"));
        k.reset("new_chat");
        assert_eq!(taken(&k, "a"), None);
        // One extension's command gets another one's suggestion.
        assert_eq!(k.set("t.ext.b", "ctrl-alt-j").unwrap(), ["Ext a"]);
        assert_eq!(taken(&k, "b"), None);
        assert_eq!(taken(&k, "a").as_deref(), Some("Ext b"));
        // Giving it to the app clears what the user set before.
        assert_eq!(k.set("new_chat", "ctrl-alt-j").unwrap(), ["Ext b"]);
        assert_eq!(k.get("t.ext.b"), "");
        // Taking an app shortcut on purpose moves it, as between the app's own commands.
        assert_eq!(k.set("t.ext.a", "secondary-s").unwrap(), ["Save file"]);
        assert_eq!((taken(&k, "a"), k.get("save")), (None, String::new()));
        // Only what really had the keys is named.
        let mut other = with_ext(&[("save", "secondary-s")]);
        assert_eq!(other.set("new_chat", "secondary-s").unwrap(), ["Save file"]);
        // Back to its default, the app's command wins again.
        k.reset("save");
        assert_eq!(taken(&k, "a").as_deref(), Some("Save file"));
    }

    #[core::prelude::v1::test]
    fn changes_for_extensions_are_saved_and_forgotten() {
        let mut k = with_ext(&[("a", "ctrl-alt-j")]);
        k.set("t.ext.a", "").unwrap();
        assert!(k.set("t.ext.unknown", "ctrl-alt-j").is_err());
        // Kept while the extension is not loaded.
        let mut back = Keymap::from_json(&k.to_json());
        assert_eq!(back.get("t.ext.a"), "");
        assert!(!back.is_default("t.ext.a"));
        back.forget_ext("t.ex");
        assert!(!back.is_default("t.ext.a"));
        back.forget_ext("t.ext");
        assert_eq!(back, Keymap::default());
    }

    #[core::prelude::v1::test]
    fn extension_shortcuts_leave_the_terminal_and_a_canvas_alone() {
        let p = KeyBindingContextPredicate::parse(EXTENSION_KEYS).unwrap();
        let ctx = |s: &str| gpui_kit::KeyContext::parse(s).unwrap();
        let editor = [ctx("Workbench"), ctx("Input mode=editor")];
        assert!(p.depth_of(&editor).is_some());
        assert!(p.depth_of(&[ctx("Workbench"), ctx("Terminal")]).is_none());
        assert!(p.depth_of(&[ctx("Workbench"), ctx("PaneCanvas")]).is_none());
    }

    #[core::prelude::v1::test]
    fn no_command_can_take_the_way_out_of_a_canvas() {
        assert!(validate("shift-escape").is_err());
    }

    /// Ctrl+Shift+V opened the Markdown preview instead of pasting.
    #[core::prelude::v1::test]
    fn the_terminal_keeps_its_keys_whatever_they_are_bound_to() {
        let mut k = Keymap::default();
        k.set("markdown_preview", "ctrl-shift-v").unwrap();
        k.set("reopen_closed_tab", "ctrl-shift-t").unwrap();
        let kept: Vec<_> = k.kept_for_terminal().iter().map(|k| resolve(k)).collect();
        for id in ["markdown_preview", "reopen_closed_tab"] {
            assert!(kept.contains(&resolve(&k.get(id))), "{id}");
        }
    }

    #[core::prelude::v1::test]
    fn pasting_in_the_terminal_shares_keys_with_what_works_elsewhere() {
        let mut k = Keymap::default();
        assert_eq!(k.get("terminal_paste"), "secondary-v");
        let moved = k.set("terminal_paste", "secondary-shift-v").unwrap();
        assert!(moved.is_empty());
        assert_eq!(k.get("markdown_preview"), "secondary-shift-v");
        assert!(k.set("save", "secondary-shift-v").unwrap() == ["Markdown preview"]);
        assert_eq!(k.get("terminal_paste"), "secondary-shift-v");
    }

    #[core::prelude::v1::test]
    fn removing_a_default_is_remembered() {
        let mut k = Keymap::default();
        k.set("save", "").unwrap();
        let back = Keymap::from_json(&k.to_json());
        assert_eq!(back.get("save"), "");
    }

    #[core::prelude::v1::test]
    fn bad_saved_values_are_dropped() {
        let k = Keymap::from_json(r#"{"save":"s","nope":"ctrl-x","rename":"ctrl-r","x":5}"#);
        assert_eq!(k.get("save"), "secondary-s");
        assert_eq!(k.get("rename"), "ctrl-r");
        assert_eq!(Keymap::from_json("not json"), Keymap::default());
    }

    #[core::prelude::v1::test]
    fn validation() {
        for ok in [
            "ctrl-s",
            "alt-enter",
            "secondary-shift-p",
            "f2",
            "ctrl-k ctrl-s",
            "cmd-,",
        ] {
            assert!(validate(ok).is_ok(), "{ok}");
        }
        // ("ctrl-" is valid: Ctrl+Minus.)
        for bad in ["s", "shift-a", "", "ctrl-k ctrl-s ctrl-x", "enter"] {
            assert!(validate(bad).is_err(), "{bad}");
        }
    }

    #[core::prelude::v1::test]
    fn display_is_readable() {
        let main = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        assert_eq!(display("secondary-shift-p"), format!("{main}+Shift+P"));
        assert_eq!(display("f2"), "F2");
        assert_eq!(display("ctrl-k ctrl-s"), "Ctrl+K Ctrl+S");
        assert_eq!(
            display("alt-enter"),
            if cfg!(target_os = "macos") {
                "⌥+Enter"
            } else {
                "Alt+Enter"
            }
        );
        assert_eq!(display(""), "");
    }

    #[core::prelude::v1::test]
    fn captured_keys_become_shortcuts() {
        let k = Keystroke::parse("ctrl-shift-k").unwrap();
        assert_eq!(from_keystroke(&k).as_deref(), Some("ctrl-shift-k"));
        let f = Keystroke::parse("f5").unwrap();
        assert_eq!(from_keystroke(&f).as_deref(), Some("f5"));
    }
}
