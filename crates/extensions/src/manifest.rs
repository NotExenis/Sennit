//! `extension.toml`: what an extension is, what it adds and what it is allowed to do.
use crate::settings::{self, SettingContribution};
use serde::{Deserialize, Serialize};

/// The newest extension API version this app implements. Version 2 added settings,
/// keybindings, hover and definitions, version 3 `[panes]` and `requires`; everything an extension
/// for an older version can do is unchanged.
pub const SUPPORTED_API: u32 = 3;
/// The oldest version that still installs and runs.
pub const MIN_API: u32 = 1;

/// Something the user approves when an extension is installed. Its WASM code must ask for what it
/// uses, and the host enforces that on every call. The last two are not for WASM code: they follow
/// from `[panes]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Permission {
    /// Show a short message in the app.
    #[serde(rename = "ui.notify")]
    UiNotify,
    /// Read the text and path of the document being edited.
    #[serde(rename = "editor.read")]
    EditorRead,
    /// Insert text into the document being edited.
    #[serde(rename = "editor.edit")]
    EditorEdit,
    /// Read files inside the open workspace folder.
    #[serde(rename = "workspace.read")]
    WorkspaceRead,
    /// Create or overwrite files inside the open workspace folder.
    #[serde(rename = "workspace.write")]
    WorkspaceWrite,
    /// Offer code completions.
    #[serde(rename = "completions")]
    Completions,
    /// Provide commands (command picker, explorer menu).
    #[serde(rename = "commands")]
    Commands,
    /// Show information about the code under the pointer or cursor. Since API 2.
    #[serde(rename = "hover")]
    Hover,
    /// Answer "Go to definition". Since API 2.
    #[serde(rename = "definitions")]
    Definitions,
    /// Bring programs that run on the computer. Since API 3.
    #[serde(rename = "panes.programs")]
    PanePrograms,
    /// Tell Claude how to work. Since API 3.
    #[serde(rename = "panes.instructions")]
    PaneInstructions,
}

/// How much trust a permission asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Low,
    Medium,
    High,
}

impl Permission {
    /// The name used in `extension.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Permission::UiNotify => "ui.notify",
            Permission::EditorRead => "editor.read",
            Permission::EditorEdit => "editor.edit",
            Permission::WorkspaceRead => "workspace.read",
            Permission::WorkspaceWrite => "workspace.write",
            Permission::Completions => "completions",
            Permission::Commands => "commands",
            Permission::Hover => "hover",
            Permission::Definitions => "definitions",
            Permission::PanePrograms => "panes.programs",
            Permission::PaneInstructions => "panes.instructions",
        }
    }

    /// Plain-words description for the review screen.
    pub fn describe(self) -> &'static str {
        match self {
            Permission::UiNotify => "Show short messages in the app",
            Permission::EditorRead => "Read the text of the file you are editing",
            Permission::EditorEdit => "Insert text into the file you are editing",
            Permission::WorkspaceRead => "Read any file inside the folder you have open",
            Permission::WorkspaceWrite => {
                "Create and overwrite files inside the folder you have open"
            }
            Permission::Completions => "Offer code completions while you type",
            Permission::Commands => "Add commands to the command picker and the explorer menu",
            Permission::Hover => "Show information about the code you point at",
            Permission::Definitions => {
                "Say where “Go to definition” leads, inside the folder you have open"
            }
            Permission::PanePrograms => {
                "Run programs on your computer, without internet. You are asked before one runs for the first time"
            }
            Permission::PaneInstructions => "Tell Claude how to work, in chats that have the pane",
        }
    }

    pub fn risk(self) -> Risk {
        match self {
            Permission::UiNotify
            | Permission::Completions
            | Permission::Commands
            | Permission::Hover
            | Permission::Definitions => Risk::Low,
            Permission::EditorRead
            | Permission::EditorEdit
            | Permission::WorkspaceRead
            | Permission::PaneInstructions => Risk::Medium,
            Permission::WorkspaceWrite | Permission::PanePrograms => Risk::High,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeContribution {
    pub name: String,
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SnippetContribution {
    /// Language name as the editor knows it (`rust`, `python`, ...), or `*` for all.
    pub language: String,
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommandContribution {
    /// Must start with the extension id and a dot.
    pub id: String,
    pub title: String,
    /// Where it appears: `palette` and/or `explorer`.
    #[serde(default)]
    pub menus: Vec<String>,
    /// For the explorer menu: `any` (default), `file`, `dir` or `ext:<extension>`.
    #[serde(default)]
    pub when: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LanguagesContribution {
    /// Languages the module answers for (`*` for all).
    pub languages: Vec<String>,
}

/// A shortcut the extension suggests for one of its own commands. The app only uses it while
/// nothing else has that shortcut, and the user can change or remove it.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KeybindingContribution {
    pub command: String,
    /// `secondary-shift-h`, or two steps: `ctrl-k ctrl-h`.
    pub key: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Contributes {
    #[serde(default)]
    pub themes: Vec<ThemeContribution>,
    #[serde(default)]
    pub snippets: Vec<SnippetContribution>,
    #[serde(default)]
    pub commands: Vec<CommandContribution>,
    #[serde(default)]
    pub completions: Option<LanguagesContribution>,
    /// Since API 2.
    #[serde(default)]
    pub hover: Option<LanguagesContribution>,
    /// Since API 2.
    #[serde(default)]
    pub definitions: Option<LanguagesContribution>,
    /// Since API 2.
    #[serde(default)]
    pub settings: Vec<SettingContribution>,
    /// Since API 2.
    #[serde(default)]
    pub keybindings: Vec<KeybindingContribution>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WasmSection {
    /// Path of the `.wasm` file inside the extension folder.
    pub module: String,
    #[serde(default)]
    pub permissions: Vec<Permission>,
}

/// What an extension brings for the pane. Since API 3. Its programs are the only code of an
/// extension that runs outside the sandbox.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PanesSection {
    /// Text file told to Claude in every chat that has the pane.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Folders with a `pane.toml`.
    #[serde(default)]
    pub programs: Vec<String>,
    /// More folders that the programs need.
    #[serde(default)]
    pub folders: Vec<String>,
    /// Lets Claude open and write programs.
    #[serde(default)]
    pub kit: Option<PaneKit>,
}

/// What Claude needs to write a program for the pane.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PaneKit {
    /// Text file that Claude reads before it writes one.
    pub guide: String,
    /// The second part, for programs that draw the pane themselves.
    pub drawing: String,
    /// Folder with the Python package that is put beside each program.
    pub helper: String,
}

impl PanesSection {
    /// The folders that are part of the extension with everything in them.
    pub fn whole_folders(&self) -> impl Iterator<Item = &String> {
        let helper = self.kit.iter().map(|k| &k.helper);
        self.programs.iter().chain(&self.folders).chain(helper)
    }

    /// The text files Claude gets.
    pub fn texts(&self) -> impl Iterator<Item = &String> {
        let kit = self.kit.iter().flat_map(|k| [&k.guide, &k.drawing]);
        self.instructions.iter().chain(kit)
    }

    fn check(&self, e: &mut Vec<String>) {
        if self.whole_folders().count() > 20 {
            e.push("panes: too many folders (max 20)".into());
        }
        if self.programs.is_empty() && !self.folders.is_empty() {
            e.push("panes.folders is only for what panes.programs need".into());
        }
        for f in self.whole_folders().chain(self.texts()) {
            if !relative_name_ok(f) {
                e.push(format!("panes: “{f}” must be a relative path"));
            }
        }
        for f in self.texts().filter(|f| !f.ends_with(".md")) {
            e.push(format!("panes: “{f}” must be a .md file"));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// `publisher.name`, lowercase letters, digits and hyphens.
    pub id: String,
    pub name: String,
    /// `major.minor.patch`.
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub author: String,
    #[serde(default)]
    pub license: String,
    /// The extension API version it was written for.
    pub api: u32,
    #[serde(default)]
    pub contributes: Contributes,
    #[serde(default)]
    pub wasm: Option<WasmSection>,
    /// Extensions it does nothing without, by id. Since API 3.
    #[serde(default)]
    pub requires: Vec<String>,
    /// Since API 3.
    #[serde(default)]
    pub panes: Option<PanesSection>,
}

impl Manifest {
    /// Parses and checks `extension.toml` text. All problems are returned together.
    pub fn parse(text: &str) -> Result<Manifest, Vec<String>> {
        let m: Manifest = toml::from_str(text).map_err(|e| {
            // Written for a newer app: say that, not which field is unknown here.
            #[derive(Deserialize)]
            struct Api {
                api: u32,
            }
            vec![match toml::from_str::<Api>(text) {
                Ok(a) if a.api > SUPPORTED_API => api_problem(a.api),
                _ => format!("extension.toml: {e}"),
            }]
        })?;
        let problems = m.validate();
        if problems.is_empty() {
            Ok(m)
        } else {
            Err(problems)
        }
    }

    /// What the user approves: what the module asks for, and what follows from `[panes]`.
    pub fn permissions(&self) -> Vec<Permission> {
        let module = self.wasm.as_ref().map(|w| w.permissions.clone());
        let mut all = module.unwrap_or_default();
        if let Some(p) = &self.panes {
            // Claude writes and starts programs with a kit.
            if p.whole_folders().next().is_some() {
                all.push(Permission::PanePrograms);
            }
            if p.texts().next().is_some() {
                all.push(Permission::PaneInstructions);
            }
        }
        all
    }

    /// Everything wrong with the manifest itself (files are checked elsewhere).
    pub fn validate(&self) -> Vec<String> {
        let mut e = Vec::new();
        if !valid_id(&self.id) {
            e.push(format!(
                "id “{}” is not valid: use publisher.name with lowercase letters, digits and hyphens",
                self.id
            ));
        }
        if !text_ok(&self.name, 1, 60) {
            e.push("name must be 1 to 60 characters".into());
        }
        if !valid_version(&self.version) {
            e.push(format!("version “{}” must look like 1.2.3", self.version));
        }
        if !text_ok(&self.author, 1, 80) {
            e.push("author must be 1 to 80 characters".into());
        }
        if self.description.chars().count() > 300 || self.description.chars().any(char::is_control)
        {
            e.push("description must be at most 300 characters on one line".into());
        }
        if self.license.chars().count() > 60 {
            e.push("license is too long".into());
        }
        if !(MIN_API..=SUPPORTED_API).contains(&self.api) {
            e.push(api_problem(self.api));
        }
        let c = &self.contributes;
        if self.api < 2 && !(c.settings.is_empty() && c.keybindings.is_empty()) {
            e.push("settings and keybindings need api = 2".into());
        }
        let asks = self.permissions();
        if self.api < 2
            && (c.hover.is_some()
                || c.definitions.is_some()
                || asks.contains(&Permission::Hover)
                || asks.contains(&Permission::Definitions))
        {
            e.push("hover and definitions need api = 2".into());
        }
        if self.api < 3 && (self.panes.is_some() || !self.requires.is_empty()) {
            e.push("panes and requires need api = 3".into());
        }
        if let Some(p) = &self.panes {
            p.check(&mut e);
        }
        if self.requires.len() > 5 {
            e.push("requires lists too many extensions (max 5)".into());
        }
        for id in &self.requires {
            if !valid_id(id) || *id == self.id {
                e.push(format!(
                    "requires: “{id}” is not the id of another extension"
                ));
            }
        }
        e.extend(settings::validate(&c.settings));
        self.check_keybindings(&mut e);
        if c.themes.len() > 20 || c.snippets.len() > 50 || c.commands.len() > 50 {
            e.push("too many contributions (max 20 themes, 50 snippet files, 50 commands)".into());
        }
        for t in &c.themes {
            if !text_ok(&t.name, 1, 60) {
                e.push(format!(
                    "theme name “{}” must be 1 to 60 characters",
                    t.name
                ));
            }
        }
        for s in &c.snippets {
            if !valid_language(&s.language) {
                e.push(format!("snippet language “{}” is not valid", s.language));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for cmd in &c.commands {
            if !cmd.id.starts_with(&format!("{}.", self.id)) || !valid_command_id(&cmd.id) {
                e.push(format!(
                    "command id “{}” must start with “{}.” and use only letters, digits, dots, hyphens and underscores",
                    cmd.id, self.id
                ));
            }
            if !seen.insert(cmd.id.clone()) {
                e.push(format!("command id “{}” is used twice", cmd.id));
            }
            if !text_ok(&cmd.title, 1, 80) {
                e.push(format!(
                    "command “{}” needs a title of 1 to 80 characters",
                    cmd.id
                ));
            }
            for m in &cmd.menus {
                if m != "palette" && m != "explorer" {
                    e.push(format!(
                        "command “{}”: unknown menu “{m}” (use palette or explorer)",
                        cmd.id
                    ));
                }
            }
            if let Some(w) = &cmd.when {
                if !valid_when(w) {
                    e.push(format!(
                        "command “{}”: `when` must be any, file, dir or ext:<extension>",
                        cmd.id
                    ));
                }
            }
        }
        for (name, part, _) in self.answers() {
            if part.languages.is_empty() || part.languages.iter().any(|l| !valid_language(l)) {
                e.push(format!("{name}.languages must list valid language names"));
            }
        }
        match &self.wasm {
            None => {
                if !c.commands.is_empty() || c.completions.is_some() {
                    e.push("commands and completions need a [wasm] module".into());
                }
                if c.hover.is_some() || c.definitions.is_some() {
                    e.push("hover and definitions need a [wasm] module".into());
                }
                if !c.settings.is_empty() {
                    e.push("settings need a [wasm] module that reads them".into());
                }
            }
            Some(w) => {
                if !relative_name_ok(&w.module) || !w.module.ends_with(".wasm") {
                    e.push(format!(
                        "wasm.module “{}” must be a relative path to a .wasm file",
                        w.module
                    ));
                }
                for p in &w.permissions {
                    if matches!(p, Permission::PanePrograms | Permission::PaneInstructions) {
                        e.push(format!("`{}` is not a permission for a module", p.name()));
                    }
                }
                let mut p = w.permissions.clone();
                p.sort_by_key(|x| x.name());
                p.dedup();
                if p.len() != w.permissions.len() {
                    e.push("wasm.permissions lists a permission twice".into());
                }
                if !c.commands.is_empty() && !w.permissions.contains(&Permission::Commands) {
                    e.push("commands need the `commands` permission".into());
                }
                for (name, _, permission) in self.answers() {
                    if !w.permissions.contains(&permission) {
                        e.push(format!("{name}: needs the `{name}` permission"));
                    }
                }
            }
        }
        e
    }

    /// The questions the module says it answers, with the permission each one needs.
    fn answers(&self) -> Vec<(&'static str, &LanguagesContribution, Permission)> {
        let c = &self.contributes;
        [
            (&c.completions, Permission::Completions),
            (&c.hover, Permission::Hover),
            (&c.definitions, Permission::Definitions),
        ]
        .into_iter()
        .filter_map(|(part, p)| Some((p.name(), part.as_ref()?, p)))
        .collect()
    }

    fn check_keybindings(&self, e: &mut Vec<String>) {
        let c = &self.contributes;
        if c.keybindings.len() > 50 {
            e.push("too many keybindings (max 50)".into());
            return;
        }
        let (mut commands, mut keys) = (
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
        );
        for k in &c.keybindings {
            if !c.commands.iter().any(|x| x.id == k.command) {
                e.push(format!(
                    "keybinding for “{}”: this extension has no such command",
                    k.command
                ));
            }
            if !commands.insert(&k.command) {
                e.push(format!(
                    "command “{}” has more than one keybinding",
                    k.command
                ));
            }
            match crate::keys::check(&k.key) {
                Ok(canonical) => {
                    if !keys.insert(canonical) {
                        e.push(format!("the shortcut “{}” is used twice", k.key));
                    }
                }
                Err(why) => e.push(format!("the shortcut for “{}” {why}", k.command)),
            }
        }
    }
}

fn api_problem(api: u32) -> String {
    format!(
        "this extension targets API {api}, but this app supports API {MIN_API} to {SUPPORTED_API}"
    )
}

pub(crate) fn text_ok(s: &str, min: usize, max: usize) -> bool {
    let n = s.chars().count();
    n >= min && n <= max && !s.chars().any(char::is_control) && s.trim() == s
}

/// No control characters and no invisible or direction-changing ones, which could make text
/// look like something else.
pub(crate) fn plain_text(s: &str) -> bool {
    !s.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{061C}')
    })
}

fn segment_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `publisher.name`, both parts lowercase letters, digits and hyphens.
pub fn valid_id(id: &str) -> bool {
    match id.split_once('.') {
        Some((a, b)) => segment_ok(a) && segment_ok(b),
        None => false,
    }
}

fn valid_version(v: &str) -> bool {
    let core = v.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    v.len() <= 40
        && parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
}

fn valid_language(l: &str) -> bool {
    l == "*"
        || (!l.is_empty()
            && l.len() <= 32
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'))
}

fn valid_command_id(id: &str) -> bool {
    id.len() <= 80
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn valid_when(w: &str) -> bool {
    matches!(w, "any" | "file" | "dir")
        || w.strip_prefix("ext:").is_some_and(|e| {
            !e.is_empty() && e.len() <= 16 && e.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

/// A relative path with safe characters and no `..` (extension folders are copied verbatim).
pub fn relative_name_ok(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 120
        && !p.starts_with('/')
        && !p.ends_with('/')
        && p.split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != ".." && !seg.starts_with('.'))
        && p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b' '))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
id = "acme.ocean"
name = "Ocean"
version = "1.2.0"
author = "Acme"
api = 1
description = "A calm theme."

[contributes]
themes = [{ name = "Ocean Dark", file = "themes/ocean.json" }]
snippets = [{ language = "rust", file = "snippets/rust.json" }]
commands = [{ id = "acme.ocean.hello", title = "Say hello", menus = ["palette", "explorer"], when = "ext:rs" }]
completions = { languages = ["rust"] }

[wasm]
module = "ext.wasm"
permissions = ["ui.notify", "completions", "commands"]
"#;

    #[test]
    fn parses_a_good_manifest() {
        let m = Manifest::parse(GOOD).unwrap();
        assert_eq!(m.id, "acme.ocean");
        assert_eq!(m.permissions().len(), 3);
        assert_eq!(m.contributes.commands[0].when.as_deref(), Some("ext:rs"));
    }

    #[test]
    fn rejects_unknown_fields_and_bad_values() {
        assert!(Manifest::parse(
            "id = \"a.b\"\nname=\"x\"\nversion=\"1.0.0\"\nauthor=\"y\"\napi=1\nsurprise=1"
        )
        .is_err());
        let bad = GOOD
            .replace("acme.ocean\"\nname", "Acme Ocean\"\nname")
            .replace("1.2.0", "one");
        let errs = Manifest::parse(&bad).unwrap_err();
        assert!(
            errs.iter().any(|e| e.contains("id")) && errs.iter().any(|e| e.contains("version")),
            "{errs:?}"
        );
        // A newer API is named as the reason, also when the manifest has fields unknown here.
        for extra in ["", "\nhover = true"] {
            let future = GOOD.replace("api = 1", &format!("api = 4{extra}"));
            assert!(Manifest::parse(&future).unwrap_err()[0].contains("API 4"));
        }
        assert!(Manifest::parse(&GOOD.replace("api = 1", "api = 0")).is_err());
    }

    /// `GOOD` for API 2, with a setting and a shortcut.
    fn v2() -> String {
        GOOD.replace("api = 1", "api = 2").replace(
            "[wasm]",
            r#"settings = [{ key = "loud", type = "boolean", title = "Loud", description = "Shout.", default = false }]
keybindings = [{ command = "acme.ocean.hello", key = "secondary-shift-h" }]

[wasm]"#,
        )
    }

    #[test]
    fn version_2_adds_settings_and_keybindings() {
        let m = Manifest::parse(&v2()).unwrap();
        assert_eq!(m.contributes.settings[0].key, "loud");
        assert_eq!(m.contributes.keybindings[0].key, "secondary-shift-h");
        // Version 1 stays what it was: the new parts are refused there.
        let old = v2().replace("api = 2", "api = 1");
        let errs = Manifest::parse(&old).unwrap_err();
        assert_eq!(errs, ["settings and keybindings need api = 2"]);
        // A manifest that uses nothing new is fine in either version.
        assert!(Manifest::parse(&GOOD.replace("api = 1", "api = 2")).is_ok());
    }

    #[test]
    fn keybindings_are_only_for_own_commands_and_well_formed() {
        let with = |list: &str| {
            Manifest::parse(&v2().replace(
                r#"{ command = "acme.ocean.hello", key = "secondary-shift-h" }"#,
                list,
            ))
        };
        for (list, why) in [
            (r#"{ command = "save", key = "ctrl-j" }"#, "no such command"),
            (
                r#"{ command = "other.ext.run", key = "ctrl-j" }"#,
                "no such command",
            ),
            (
                r#"{ command = "acme.ocean.hello", key = "j" }"#,
                "needs ctrl",
            ),
            (
                r#"{ command = "acme.ocean.hello", key = "ctrl-j", when = "x" }"#,
                "unknown field",
            ),
            (
                r#"{ command = "acme.ocean.hello", key = "ctrl-j" }, { command = "acme.ocean.hello", key = "ctrl-l" }"#,
                "more than one",
            ),
            (
                r#"{ command = "acme.ocean.hello", key = "ctrl-shift-j" }, { command = "acme.ocean.hello", key = "shift-ctrl-j" }"#,
                "used twice",
            ),
        ] {
            let errs = with(list).unwrap_err();
            assert!(errs.iter().any(|e| e.contains(why)), "{list}: {errs:?}");
        }
        let many = vec![r#"{ command = "acme.ocean.hello", key = "ctrl-j" }"#; 51].join(",");
        assert!(with(&many).unwrap_err()[0].contains("too many"));
    }

    #[test]
    fn hover_and_definitions_need_api_2_a_module_and_permissions() {
        let text = v2()
            .replace(
                "[wasm]",
                "hover = { languages = [\"rust\"] }\ndefinitions = { languages = [\"*\"] }\n\n[wasm]",
            )
            .replace("\"commands\"]", "\"commands\", \"hover\", \"definitions\"]");
        let m = Manifest::parse(&text).unwrap();
        assert_eq!(m.contributes.hover.unwrap().languages, ["rust"]);
        let fails = |text: &str, why: &str| {
            let errs = Manifest::parse(text).unwrap_err();
            assert!(errs.iter().any(|e| e.contains(why)), "{why}: {errs:?}");
        };
        fails(
            &text.replace("api = 2", "api = 1"),
            "hover and definitions need api = 2",
        );
        fails(
            &GOOD.replace("\"commands\"]", "\"commands\", \"hover\"]"),
            "hover and definitions need api = 2",
        );
        fails(
            &text.replace(", \"hover\"", ""),
            "hover: needs the `hover` permission",
        );
        fails(
            &text.replace(", \"definitions\"", ""),
            "`definitions` permission",
        );
        fails(
            &text.replace("[\"*\"]", "[]"),
            "definitions.languages must list",
        );
        fails(
            text.split("[wasm]").next().unwrap(),
            "hover and definitions need a [wasm]",
        );
    }

    #[test]
    fn version_3_adds_panes_and_requires() {
        let head = "id = \"acme.lab\"\nname = \"Lab\"\nversion = \"1.0.0\"\nauthor = \"Acme\"\n";
        let panes =
            "[panes]\ninstructions = \"agent.md\"\nprograms = [\"lab\"]\nfolders = [\"shared\"]\n";
        let requires = "requires = [\"sennit.panes\"]\n";
        let m = Manifest::parse(&format!("{head}api = 3\n{requires}{panes}")).unwrap();
        assert_eq!(m.requires, ["sennit.panes"]);
        let asks = [Permission::PanePrograms, Permission::PaneInstructions];
        assert_eq!(m.permissions(), asks);
        assert_eq!(asks.map(Permission::risk), [Risk::High, Risk::Medium]);
        let kit = "[panes.kit]\nguide = \"g.md\"\ndrawing = \"d.md\"\nhelper = \"py/x\"\n";
        let m = Manifest::parse(&format!("{head}api = 3\n{kit}")).unwrap();
        assert_eq!(m.permissions(), asks);

        let fails = |text: String, why: &str| {
            let errs = Manifest::parse(&text).unwrap_err();
            assert!(errs.iter().any(|e| e.contains(why)), "{why}: {errs:?}");
        };
        fails(format!("{head}api = 2\n{panes}"), "need api = 3");
        fails(format!("{head}api = 2\n{requires}"), "need api = 3");
        fails(
            format!("{head}api = 3\nrequires = [\"acme.lab\"]"),
            "requires",
        );
        for (from, to) in [
            ("\"lab\"", "\"../lab\""),
            ("shared", "/shared"),
            ("agent.md", "agent.py"),
        ] {
            let bad = panes.replace(from, to);
            fails(format!("{head}api = 3\n{bad}"), "panes: ");
        }
        // Not something a module can ask for.
        let module = GOOD.replace("\"commands\"]", "\"commands\", \"panes.programs\"]");
        fails(module, "not a permission for a module");
    }

    #[test]
    fn settings_need_a_module() {
        let text = v2();
        let no_wasm = text.split("[wasm]").next().unwrap();
        let errs = Manifest::parse(no_wasm).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("settings need a [wasm]")));
    }

    #[test]
    fn commands_and_completions_need_a_module_and_permissions() {
        let no_perm = GOOD.replace(
            "permissions = [\"ui.notify\", \"completions\", \"commands\"]",
            "permissions = [\"ui.notify\"]",
        );
        let errs = Manifest::parse(&no_perm).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("`commands` permission")));
        assert!(errs.iter().any(|e| e.contains("`completions` permission")));
        let no_wasm = GOOD.split("[wasm]").next().unwrap();
        assert!(Manifest::parse(no_wasm)
            .unwrap_err()
            .iter()
            .any(|e| e.contains("need a [wasm]")));
        let wrong_prefix = GOOD.replace("acme.ocean.hello", "other.thing.hello");
        assert!(Manifest::parse(&wrong_prefix).is_err());
    }

    #[test]
    fn ids_paths_and_permissions() {
        assert!(valid_id("acme.ocean") && valid_id("a-b.c1"));
        for bad in ["ocean", "Acme.ocean", "a..b", ".a", "a.", "a.-b", "a.b.c"] {
            assert!(!valid_id(bad), "{bad}");
        }
        assert!(relative_name_ok("themes/ocean.json") && relative_name_ok("a b.wasm"));
        for bad in [
            "../x", "/abs", "a//b", ".hidden", "a/.b", "a\\b", "x/", "", "a/../b", "é.json",
        ] {
            assert!(!relative_name_ok(bad), "{bad:?}");
        }
        assert!(Permission::WorkspaceWrite.risk() > Permission::EditorRead.risk());
        for p in [
            Permission::UiNotify,
            Permission::EditorEdit,
            Permission::Commands,
        ] {
            assert!(!p.describe().is_empty());
            let t = toml::to_string(&WasmSection {
                module: "a.wasm".into(),
                permissions: vec![p],
            })
            .unwrap();
            assert!(t.contains(p.name()), "{t}");
        }
    }
}
