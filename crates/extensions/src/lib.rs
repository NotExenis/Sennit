//! Extensions: packages anyone can write, checked before they are installed, and sandboxed
//! WebAssembly code that can only do what the user approved. An extension can also bring programs
//! for the pane, which run outside the sandbox: here they are only checked and copied. No UI code here.
//!
//! An extension is a folder with `extension.toml`, optional theme and snippet JSON files and
//! an optional `.wasm` module, or a `[panes]` section. See `docs/EXTENSIONS.md` for the author's guide.
mod code_info;
mod install;
mod keys;
mod manifest;
mod package;
mod runtime;
mod settings;
mod snippets;
mod theme;
mod wasm;

pub use code_info::{Definition, HoverText, PositionRequest};
pub use install::{
    install, list, missing, runnable_now, set_enabled, uninstall, Installed, Integrity,
};
pub use manifest::{
    valid_id, CommandContribution, Contributes, KeybindingContribution, LanguagesContribution,
    Manifest, PaneKit, PanesSection, Permission, Risk, MIN_API, SUPPORTED_API,
};
pub use package::{hash_dir, inspect_dir, FileEntry, Package, Report};
pub use runtime::{
    apply_writes, CallContext, CallError, CompletionItem, CompletionRequest, Effects, FileWrite,
    Runtime,
};
pub use settings::{
    resolve_settings, SettingContribution, SettingDefault, SettingOption, SettingType,
    MAX_SETTING_TEXT,
};
pub use snippets::{expand as expand_snippet, parse as parse_snippets, Expansion, Snippet, Stop};
pub use theme::validate as validate_theme;
pub use wasm::{ModuleInfo, HOST_FUNCS};
