//! Keyboard shortcuts: the commands that can have one, their defaults, the user's changes
//! (saved as JSON in the `keybindings` setting), and turning them into gpui key bindings.
//!
//! Shortcuts are written the way gpui parses them: `ctrl-shift-p`, `f2`, `alt-enter`, and
//! `secondary-s` for "Ctrl on Linux/Windows, Cmd on macOS". A chord is two of them separated
//! by a space (`ctrl-k ctrl-s`). An empty string means "no shortcut".
use crate::workbench as wb;
use gpui_kit::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, Keystroke, NoAction,
    OperatingSystem,
};
use std::collections::BTreeMap;
use std::rc::Rc;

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

/// Categories in the order the settings page shows them.
pub const CATEGORIES: &[&str] = &[
    "General",
    "Files",
    "Search",
    "Editor",
    "View",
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

/// The user's changes on top of the defaults: command id -> shortcut ("" = removed).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Keymap {
    overrides: BTreeMap<String, String>,
}

impl Keymap {
    /// Reads saved changes. Unknown commands and shortcuts that no longer parse are dropped.
    pub fn from_json(text: &str) -> Self {
        let mut map = Keymap::default();
        if let Ok(serde_json::Value::Object(o)) = serde_json::from_str(text) {
            for (id, v) in o {
                if let (Some(_), Some(keys)) = (command(&id), v.as_str()) {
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
            None => command(id)
                .map(|c| c.default.to_string())
                .unwrap_or_default(),
        }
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
    /// shortcut loses it, so one key never means two things; their titles are returned.
    pub fn set(&mut self, id: &str, keys: &str) -> Result<Vec<&'static str>, String> {
        if command(id).is_none() {
            return Err("Unknown command.".into());
        }
        let keys = normalize(keys);
        if !keys.is_empty() {
            validate(&keys)?;
        }
        let mut taken_from = Vec::new();
        if !keys.is_empty() {
            for c in COMMANDS.iter().filter(|c| c.id != id) {
                if same_keys(&self.get(c.id), &keys) {
                    self.store(c.id, String::new());
                    taken_from.push(c.title);
                }
            }
        }
        self.store(id, keys);
        Ok(taken_from)
    }

    /// Saves a value, dropping the override when it equals the default.
    fn store(&mut self, id: &str, keys: String) {
        let default = command(id).map(|c| c.default).unwrap_or("");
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
            if keys.is_empty() {
                continue;
            }
            let ctx = if c.category == "Editor" && c.id != "go_to_line" {
                &editor
            } else {
                &workbench
            };
            out.extend(load(&keys, (c.action)(), ctx));
            // The shell gets Ctrl+key itself (Cmd shortcuts on macOS do not collide).
            if c.terminal_passthrough && resolve(&keys).starts_with("ctrl-") {
                out.extend(load(&keys, Box::new(NoAction), &terminal));
            }
        }
        for keys in ["tab", "shift-tab"] {
            out.extend(load(keys, Box::new(NoAction), &terminal));
        }
        out
    }
}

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
    !a.is_empty() && resolve(&normalize(a)) == resolve(&normalize(b))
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
        let os = if cfg!(target_os = "macos") {
            OperatingSystem::Mac
        } else if cfg!(windows) {
            OperatingSystem::Windows
        } else {
            OperatingSystem::Linux
        };
        let k = Keystroke::parse_with_os(&resolved, os)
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
