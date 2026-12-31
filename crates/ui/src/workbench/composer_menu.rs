//! The list above the message box while an `@word` or a `/command` is typed, worked from the
//! keyboard, and what its rows put in the message. Also: code from the editor to the chat.
use super::chat_extras::{mention_at, rank_files};
use super::symbols;
use super::Workbench;
use crate::composer::{self, Prompts, Recall};
use crate::shape::Corners as _;
use crate::widgets::icon_button;
use crate::{bridge, git, untitled, workspace};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Enter, Escape, IndentInline, MoveDown, MoveUp, RopeExt as _};
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use lsp_types::DiagnosticSeverity;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use store::Role;

/// Most rows of each kind.
const FILES: usize = 8;
const SYMBOLS: usize = 5;
const COMMANDS: usize = 60;
/// Most files listed from the folder.
const FILES_MAX: usize = 20_000;
/// Lines taken from the terminal, and problems from the language servers.
const TERMINAL_LINES: usize = 200;
const PROBLEMS: usize = 100;
/// The settings key of the saved prompts.
const PROMPTS: &str = "prompts";
/// Where longer text for a message is kept, inside the app's data folder, and for how long.
const CONTEXT_DIR: &str = "chat-context";
const CONTEXT_DAYS: u64 = 30;
/// Rows of the message box: as usual, and made bigger.
const ROWS: (usize, usize) = (2, 10);
const BIG_ROWS: (usize, usize) = (16, 30);

actions!(composer, [AddToChat, FixWithAi]);

/// The files and folders of a project, for `@`.
pub(crate) struct Listed {
    root: PathBuf,
    files: Vec<PathBuf>,
    folders: Vec<PathBuf>,
}

/// What the message box remembers besides its text.
#[derive(Default)]
pub(crate) struct Composer {
    listed: Option<Listed>,
    listing: bool,
    /// Names found for the last `@word` that was looked up.
    names: (String, Vec<(PathBuf, lsp::Symbol)>),
    name_search: Option<(String, Task<()>)>,
    /// What the selected row was picked for; typing on starts at the top again.
    typed: String,
    selected: usize,
    scroll: ScrollHandle,
    /// The list was closed with Escape for the word that starts here.
    closed: Option<(char, usize)>,
    recall: Recall,
    pub(super) prompts: Prompts,
    big: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Pick {
    Path(PathBuf),
    Name(PathBuf, usize),
    OpenFile,
    Selection,
    Problems,
    GitChanges,
    Terminal,
    Browse,
    Skill(String),
    Prompt(String),
    Clear,
    Usage,
}

#[derive(Clone)]
struct Row {
    pick: Pick,
    icon: IconName,
    label: String,
    detail: String,
}

/// The rows for what is typed now, and the text a picked row takes the place of.
struct Menu {
    range: Range<usize>,
    rows: Vec<Row>,
}

fn row(pick: Pick, icon: IconName, label: impl Into<String>, detail: impl Into<String>) -> Row {
    Row {
        pick,
        icon,
        label: label.into(),
        detail: detail.into(),
    }
}

/// Whether what is typed after `@` or `/` asks for a row: the start of any word in its label.
fn asks_for(query: &str, label: &str) -> bool {
    let query = query.to_lowercase();
    let label = label.to_lowercase();
    label.starts_with(&query) || label.split([' ', '-']).any(|w| w.starts_with(&query))
}

/// A problem's text without the empty lines some servers put in it.
fn message_text(text: &str) -> String {
    let lines = text.lines().map(str::trim_end).filter(|l| !l.is_empty());
    lines.collect::<Vec<_>>().join("\n    ")
}

/// Writes text for a message to a file in the data folder. Blocking.
fn keep(dir: &Path, name: &str, text: &str) -> Result<PathBuf, String> {
    let failed = |e: std::io::Error| format!("Could not save the text for the message: {e}");
    std::fs::create_dir_all(dir).map_err(failed)?;
    let old = Duration::from_secs(CONTEXT_DAYS * 24 * 60 * 60);
    for e in std::fs::read_dir(dir).map_err(failed)?.flatten() {
        let age = e.metadata().and_then(|m| m.modified()).ok();
        if age.and_then(|t| t.elapsed().ok()).is_some_and(|a| a > old) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let (stem, end) = name.rsplit_once('.').unwrap_or((name, "txt"));
    let path = dir.join(format!("{stem}-{stamp}.{end}"));
    std::fs::write(&path, text).map_err(failed)?;
    Ok(path)
}

fn severity_word(severity: Option<DiagnosticSeverity>) -> &'static str {
    match severity {
        Some(DiagnosticSeverity::ERROR) | None => "error",
        Some(DiagnosticSeverity::WARNING) => "warning",
        _ => "info",
    }
}

impl Workbench {
    pub(crate) fn load_prompts(&mut self) {
        let saved = self.db.get_setting(PROMPTS).ok().flatten();
        self.composer.prompts = Prompts::from_json(&saved.unwrap_or_default());
    }

    /// The folder `@` lists. A server's folders are too slow to go through.
    fn listed_root(&self) -> Option<PathBuf> {
        let here = self.remote.is_none() && self.server_of(self.current).is_none();
        let open = || self.workspace.clone().filter(|_| here);
        self.chat_home.clone().or_else(open)
    }

    fn list_project(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer.listing {
            return;
        }
        self.composer.listing = true;
        cx.spawn_in(window, async move |this, cx| {
            let listed = cx
                .background_spawn(async move {
                    let files = workspace::list_files(&root, FILES_MAX).0;
                    let folders = composer::folders_of(&files, &root);
                    Listed {
                        root,
                        files,
                        folders,
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.composer.listing = false;
                this.composer.listed = Some(listed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks the language servers for names like `query`. A newer word drops the one before it.
    fn look_up_names(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        let asked = self.composer.name_search.as_ref().map(|(q, _)| q.as_str());
        if query.chars().count() < 2 || asked == Some(query) {
            return;
        }
        let servers = self.symbol_servers();
        if servers.is_empty() {
            return;
        }
        let root = self.workspace.clone().unwrap_or_default();
        let q = query.to_string();
        let task = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let word = q.clone();
            let mut found = bridge::run(async move {
                let ask = |s: Arc<lsp::Server>| {
                    let word = word.clone();
                    tokio::spawn(async move { s.find_symbols(&word).await })
                };
                let asked: Vec<_> = servers.into_iter().map(ask).collect();
                let mut all = Vec::new();
                for a in asked {
                    if let Ok(Ok(list)) = a.await {
                        all.extend(list);
                    }
                }
                all
            })
            .await
            .unwrap_or_default();
            symbols::rank(&mut found, &q, &root);
            found.retain(|(path, _)| path.starts_with(&root));
            this.update(cx, |this, cx| {
                this.composer.names = (q, found);
                cx.notify();
            })
            .ok();
        });
        self.composer.name_search = Some((query.to_string(), task));
    }

    /// The list for what stands before the cursor, if there is anything to offer.
    fn composer_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Menu> {
        let (text, cursor) = {
            let s = self.chat_input.read(cx);
            (s.value().to_string(), s.cursor())
        };
        let command = text
            .strip_prefix('/')
            .filter(|c| !c.contains(char::is_whitespace));
        let (sign, start, rows) = if let Some(typed) = command {
            ('/', 0, self.command_rows(typed))
        } else if let Some((start, query)) = mention_at(&text, cursor) {
            if self.composer.closed == Some(('@', start)) {
                return None;
            }
            ('@', start, self.mention_rows(query, window, cx))
        } else {
            self.composer.closed = None;
            return None;
        };
        if self.composer.closed == Some((sign, start)) || rows.is_empty() {
            return None;
        }
        let end = if sign == '/' { text.len() } else { cursor };
        let typed = &text[start..end];
        if self.composer.typed != typed {
            self.composer.typed = typed.to_string();
            self.composer.selected = 0;
            self.composer.scroll.scroll_to_item(0);
        }
        self.composer.selected = self.composer.selected.min(rows.len() - 1);
        Some(Menu {
            range: start..end,
            rows,
        })
    }

    fn command_rows(&self, typed: &str) -> Vec<Row> {
        let mut rows = Vec::new();
        let own = [
            (Pick::Clear, "clear", IconName::Plus, "Start a new chat"),
            (
                Pick::Usage,
                "usage",
                IconName::Gauge,
                "Show the limits of your accounts",
            ),
        ];
        for (pick, name, icon, detail) in own {
            if name.starts_with(&typed.to_lowercase()) {
                rows.push(row(pick, icon, format!("/{name}"), detail));
            }
        }
        for p in self.composer.prompts.0.iter() {
            if asks_for(typed, &p.name) {
                let detail = p.text.lines().next().unwrap_or("").to_string();
                let pick = Pick::Prompt(p.name.clone());
                rows.push(row(
                    pick,
                    IconName::Bookmark,
                    format!("/{}", p.name),
                    detail,
                ));
            }
        }
        if let Some(account) = self.selected {
            for s in &self.library {
                if asks_for(typed, &s.name) && self.skill_enabled(account, &s.name) {
                    let pick = Pick::Skill(s.name.clone());
                    let label = format!("/{}", s.name);
                    rows.push(row(pick, IconName::Sparkles, label, s.description.clone()));
                }
            }
        }
        // The closest names first; equals stay in order.
        rows.sort_by_key(|r| !r.label[1..].starts_with(typed));
        rows.truncate(COMMANDS);
        rows
    }

    fn mention_rows(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Row> {
        let mut rows = Vec::new();
        let tab = self.tabs.get(self.active).filter(|t| t.image.is_none());
        let mut offer = |pick, icon, label: &str, detail: String| {
            if query.is_empty() || asks_for(query, label) {
                rows.push(row(pick, icon, label, detail));
            }
        };
        if let Some(t) = tab {
            let name = super::files::file_name(&t.path);
            let selected = t.in_use().read(cx).selected_range();
            if !selected.is_empty() {
                offer(
                    Pick::Selection,
                    IconName::TextCursorInput,
                    "Selected code",
                    name.clone(),
                );
            }
            if !untitled::is_untitled(&t.path) {
                offer(Pick::OpenFile, IconName::FileCode, "Open file", name);
            }
        }
        let problems: usize = self.lsp.diagnostics.values().map(Vec::len).sum();
        if problems > 0 {
            offer(
                Pick::Problems,
                IconName::TriangleAlert,
                "Problems",
                format!("{problems} from the language servers"),
            );
        }
        if self.git.is_some() {
            let detail = "What is not committed yet".to_string();
            offer(Pick::GitChanges, IconName::GitBranch, "Git changes", detail);
        }
        if self.terminal.is_some() {
            offer(
                Pick::Terminal,
                IconName::Terminal,
                "Terminal output",
                format!("The last {TERMINAL_LINES} lines"),
            );
        }
        offer(
            Pick::Browse,
            IconName::FolderOpen,
            "Choose files…",
            "From anywhere on this computer".into(),
        );
        if let Some(root) = self.listed_root() {
            match &self.composer.listed {
                Some(l) if l.root == root => {
                    // Files before folders, as those are asked for far more often.
                    for (list, icon, end) in [
                        (&l.files, IconName::File, ""),
                        (&l.folders, IconName::Folder, "/"),
                    ] {
                        for path in rank_files(list, &root, query, FILES) {
                            let rel = path.strip_prefix(&root).unwrap_or(&path);
                            let dir = rel.parent().map(|p| p.display().to_string());
                            let label = format!("{}{end}", super::files::file_name(&path));
                            rows.push(row(
                                Pick::Path(path.clone()),
                                icon,
                                label,
                                dir.unwrap_or_default(),
                            ));
                        }
                        if query.is_empty() {
                            break;
                        }
                    }
                }
                _ => self.list_project(root, window, cx),
            }
        }
        self.look_up_names(query, window, cx);
        let (asked, names) = &self.composer.names;
        // While the servers look for a longer word, what fits of the last answer stays.
        if !query.is_empty() && !asked.is_empty() && query.starts_with(asked.as_str()) {
            let lower = query.to_lowercase();
            let fit = names
                .iter()
                .filter(|(_, s)| s.name.to_lowercase().contains(&lower));
            for (path, s) in fit.take(SYMBOLS) {
                let line = s.at.line as usize + 1;
                rows.push(row(
                    Pick::Name(path.clone(), line),
                    IconName::Braces,
                    s.name.clone(),
                    format!("{}:{line}", self.relative(path)),
                ));
            }
        }
        rows
    }

    /// Puts what a row stands for in the message.
    fn pick_row(
        &mut self,
        pick: Pick,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.chat_input.read(cx).value().to_string();
        match pick {
            Pick::Clear | Pick::Usage => {
                let command = if pick == Pick::Clear {
                    "/clear"
                } else {
                    "/usage"
                };
                self.set_message(command.into(), None, window, cx);
                self.send(window, cx);
                return;
            }
            Pick::Skill(name) => return self.set_message(format!("/{name} "), None, window, cx),
            Pick::Prompt(name) => {
                let found = self.composer.prompts.0.iter().find(|p| p.name == name);
                if let Some(text) = found.map(|p| p.text.clone()) {
                    self.set_message(text, None, window, cx);
                }
                return;
            }
            _ => {}
        }
        // The `@word` leaves the message; what it stood for comes with it.
        let (Some(a), Some(b)) = (text.get(..range.start), text.get(range.end..)) else {
            return;
        };
        let rest = format!("{a}{}", b.strip_prefix(' ').unwrap_or(b));
        self.set_message(rest, Some(range.start), window, cx);
        let active = self.tabs.get(self.active);
        match pick {
            Pick::Path(path) => self.attach_path(&path, cx),
            Pick::OpenFile => {
                if let Some(path) = active.map(|t| t.path.clone()) {
                    self.attach_path(&path, cx);
                }
            }
            Pick::Name(path, line) => self.attach_lines(&path, line, line, cx),
            Pick::Selection => self.add_selection(self.active, window, cx),
            Pick::Problems => {
                let text = self.problems_text(None);
                self.add_context("Problems", "problems.txt", "", text, window, cx);
            }
            Pick::GitChanges => self.add_git_changes(window, cx),
            Pick::Terminal => {
                let lines = self.terminal.as_ref().map(|p| p.term.history_lines());
                let text = composer::last_output(&lines.unwrap_or_default(), TERMINAL_LINES);
                self.add_context("Terminal output", "terminal.txt", "", text, window, cx);
            }
            Pick::Browse => self.browse_files(window, cx),
            Pick::Skill(_) | Pick::Prompt(_) | Pick::Clear | Pick::Usage => {}
        }
    }

    /// Replaces the text of the message box and puts the cursor in it.
    fn set_message(
        &mut self,
        text: String,
        cursor: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = cursor.unwrap_or(text.len());
        self.chat_input.update(cx, |s, cx| {
            s.set_value(text, window, cx);
            s.set_selected_range(at..at, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// Adds `add` to the message as a paragraph of its own, where the cursor is.
    fn add_to_message(&mut self, add: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (text, at) = {
            let s = self.chat_input.read(cx);
            (s.value().to_string(), s.cursor())
        };
        let (text, at) = composer::put_in(&text, at, at, add);
        self.show_chat_pane();
        self.set_message(text, Some(at), window, cx);
    }

    /// Adds text to the message: short text in it, longer text as an attached file, so the
    /// message stays readable. The agent reads the file itself.
    fn add_context(
        &mut self,
        title: &str,
        name: &'static str,
        lang: &str,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.trim().is_empty() {
            self.say(&format!("{title}: there is nothing to add."), cx);
            return;
        }
        if composer::fits_inline(&text) {
            let add = format!("{title}:\n\n{}", composer::block(lang, &text));
            self.add_to_message(&add, window, cx);
            return;
        }
        let dir = self.root.join(CONTEXT_DIR);
        let chat = self.current;
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn(async move { keep(&dir, name, &text) })
                .await;
            this.update(cx, |this, cx| match saved {
                // Another chat is in front by now: it is not for that one.
                Ok(_) if this.current != chat => {}
                Ok(path) => this.attach_path(&path, cx),
                Err(e) => {
                    this.notice = e;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn add_git_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.git.as_ref().map(|g| g.root.clone()) else {
            return;
        };
        let chat = self.current;
        cx.spawn_in(window, async move |this, cx| {
            let diff = cx
                .background_spawn(async move { git::all_changes(&root) })
                .await;
            this.update_in(cx, |this, window, cx| match diff {
                _ if this.current != chat => {}
                Ok(text) => {
                    this.add_context("Git changes", "git-changes.diff", "diff", text, window, cx)
                }
                Err(e) => this.say(&format!("git: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    fn browse_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = rx.await else { return };
            this.update(cx, |this, cx| match answer {
                Ok(paths) => {
                    for path in paths.unwrap_or_default() {
                        this.attach_path(&path, cx);
                    }
                }
                Err(e) => this.say(&format!("Could not open the file dialog: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// The problems of one file, or of all, one per line: errors first.
    fn problems_text(&self, only: Option<&Path>) -> String {
        let mut lines: Vec<(bool, String)> = Vec::new();
        for (path, list) in &self.lsp.diagnostics {
            if only.is_some_and(|o| o != path) {
                continue;
            }
            for d in list {
                let word = severity_word(d.severity);
                let at = d.range.start.line + 1;
                let what = message_text(&d.message);
                let line = format!("{}:{at}: {word}: {what}", self.relative(path));
                lines.push((word != "error", line));
            }
        }
        lines.sort_by_key(|(later, _)| *later);
        let more = lines.len().saturating_sub(PROBLEMS);
        let mut text: Vec<String> = lines.into_iter().take(PROBLEMS).map(|(_, l)| l).collect();
        if more > 0 {
            text.push(format!("… and {more} more"));
        }
        text.join("\n")
    }

    /// Attaches lines of a file (counted from 1) as `path:from-to`.
    fn attach_lines(&mut self, path: &Path, from: usize, to: usize, cx: &mut Context<Self>) {
        let lines = if from == to {
            format!(":{from}")
        } else {
            format!(":{from}-{to}")
        };
        let mut name = path.as_os_str().to_os_string();
        name.push(lines);
        self.attach_path(Path::new(&name), cx);
    }

    /// The code selected in tab `i`: as a place to read when the file is saved, otherwise as it
    /// is, since the agent only sees what is on the disk.
    fn add_selection(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.get(i).filter(|t| t.image.is_none()) else {
            return;
        };
        let (path, dirty) = (t.path.clone(), t.dirty);
        let (range, from, to, code) = {
            let e = t.in_use().read(cx);
            let range = e.selected_range();
            let text = e.text();
            let last = text.offset_to_position(range.end);
            let from = text.offset_to_position(range.start).line as usize + 1;
            // A selection up to the start of a line does not hold that line.
            let to = last.line as usize + usize::from(last.character > 0);
            let code = e.selected_text().to_string();
            (range, from, to.max(from), code)
        };
        if range.is_empty() {
            return;
        }
        if !dirty && !untitled::is_untitled(&path) {
            self.attach_lines(&path, from, to, cx);
            return;
        }
        let lang = workspace::language_name(&path);
        let title = format!("{} (not saved yet), line {from}", self.relative(&path));
        self.add_context(&title, "code.txt", lang, code, window, cx);
    }

    /// Ctrl+L: the selected code goes to the chat, and the cursor to the message box.
    fn add_to_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from_editor = self
            .tabs
            .iter()
            .position(|t| t.has_focus(window, cx))
            .filter(|_| !self.agent_view.active);
        if let Some(i) = from_editor {
            self.add_selection(i, window, cx);
        }
        self.screen = super::Screen::Workbench;
        self.show_chat_pane();
        self.chat_input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Writes a message about the problems at the cursor. The user sends it.
    pub(crate) fn fix_with_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self
            .focused_text_tab(window, cx)
            .and_then(|i| self.tabs.get(i))
        else {
            self.say("Put the cursor on a problem in the editor first.", cx);
            return;
        };
        let (path, dirty) = (t.path.clone(), t.dirty);
        let (from, to) = {
            let e = t.in_use().read(cx);
            let range = e.selected_range();
            let line = |at| e.text().offset_to_position(at).line;
            (line(range.start), line(range.end))
        };
        let all = self.lsp.diagnostics.get(&path);
        let here: Vec<String> = all
            .into_iter()
            .flatten()
            .filter(|d| d.range.start.line <= to && from <= d.range.end.line)
            .map(|d| {
                let word = severity_word(d.severity);
                let what = message_text(&d.message);
                format!("line {}: {word}: {what}", d.range.start.line + 1)
            })
            .collect();
        if here.is_empty() {
            self.say("There is no problem reported on this line.", cx);
            return;
        }
        let what = if here.len() == 1 {
            "this problem"
        } else {
            "these problems"
        };
        let name = self.relative(&path);
        let list = composer::block("", &here.join("\n"));
        let text = format!("Fix {what} in `{name}`:\n\n{list}");
        self.screen = super::Screen::Workbench;
        self.add_to_message(&text, window, cx);
        if dirty {
            self.say("Save the file first: the agent reads it from the disk.", cx);
        }
    }

    /// Saves the message as a prompt, or shows the saved ones when nothing is written.
    pub(super) fn save_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.chat_input.read(cx).value().trim().to_string();
        if text.is_empty() || text.starts_with('/') {
            self.composer.closed = None;
            self.set_message("/".into(), None, window, cx);
            return;
        }
        let skills: Vec<String> = self.library.iter().map(|s| s.name.clone()).collect();
        let taken = |n: &str| matches!(n, "clear" | "usage") || skills.iter().any(|s| s == n);
        let name = self.composer.prompts.add(&text, taken);
        self.store_prompts();
        self.say(&format!("Saved. Type /{name} to use it again."), cx);
    }

    fn store_prompts(&mut self) {
        let json = self.composer.prompts.to_json();
        if let Err(e) = self.db.set_setting(PROMPTS, &json) {
            self.notice = format!("Could not save the prompt: {e}");
        }
    }

    fn remove_prompt(&mut self, name: &str, cx: &mut Context<Self>) {
        self.composer.prompts.remove(name);
        self.store_prompts();
        cx.notify();
    }

    /// Starts an `@word` at the cursor, which opens the list.
    pub(super) fn start_mention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, at) = {
            let s = self.chat_input.read(cx);
            (s.value().to_string(), s.cursor())
        };
        let (Some(a), Some(b)) = (text.get(..at), text.get(at..)) else {
            return;
        };
        let gap = if a.is_empty() || a.ends_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        let head = format!("{a}{gap}@");
        self.composer.closed = None;
        self.set_message(format!("{head}{b}"), Some(head.len()), window, cx);
    }

    /// The buttons under the message box.
    pub(super) fn composer_tools(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(
                icon_button(
                    "attach-file",
                    IconName::Paperclip,
                    "Add files, code, problems, changes or terminal output (@)",
                )
                .flex_none()
                .on_click(cx.listener(|this, _, window, cx| this.start_mention(window, cx))),
            )
            .child(
                icon_button(
                    "attempt-from-chat",
                    IconName::Columns2,
                    "Try this on several accounts at once, each in its own copy",
                )
                .flex_none()
                .disabled(self.workspace.is_none() || self.remote.is_some())
                .on_click(cx.listener(|this, _, window, cx| this.new_attempt_form(window, cx))),
            )
            .children(self.computer_button(cx))
            .child(
                icon_button(
                    "save-prompt",
                    IconName::Bookmark,
                    if self.chat_input.read(cx).value().trim().is_empty() {
                        "Saved prompts and skills (/)"
                    } else {
                        "Save this message to use it again"
                    },
                )
                .flex_none()
                .on_click(cx.listener(|this, _, window, cx| this.save_prompt(window, cx))),
            )
            .child(
                icon_button(
                    "big-composer",
                    if self.composer.big {
                        IconName::Minimize2
                    } else {
                        IconName::Maximize2
                    },
                    if self.composer.big {
                        "Smaller message box"
                    } else {
                        "Bigger message box"
                    },
                )
                .flex_none()
                .on_click(cx.listener(|this, _, window, cx| this.toggle_big_composer(window, cx))),
            )
            .into_any_element()
    }

    pub(super) fn toggle_big_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.big = !self.composer.big;
        let (min, max) = if self.composer.big { BIG_ROWS } else { ROWS };
        self.chat_input.update(cx, |s, cx| {
            s.set_auto_grow(min, max, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// Up or Down in the message box. Returns whether the key was used.
    fn composer_arrow(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(menu) = self.composer_menu(window, cx) {
            let n = menu.rows.len();
            let step = if up { n - 1 } else { 1 };
            self.composer.selected = (self.composer.selected + step) % n;
            self.composer.scroll.scroll_to_item(self.composer.selected);
            cx.notify();
            return true;
        }
        if self.editing.is_some() || self.planning {
            return false;
        }
        let text = self.chat_input.read(cx).value().to_string();
        let sent: Vec<String> = self
            .messages
            .iter()
            .filter(|m| m.role == Role::User)
            .map(|m| super::chat::split_attachments(&m.content).0)
            .collect();
        match self.composer.recall.step(up, &text, &sent) {
            Some(text) => {
                // A recalled `/command` or `@word` is not being typed.
                self.composer.closed = Some(('/', 0));
                self.set_message(text, None, window, cx);
                true
            }
            None => false,
        }
    }

    /// Enter or Tab: picks the selected row. Returns whether there was one.
    fn composer_pick(&mut self, tab: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(mut menu) = self.composer_menu(window, cx) else {
            return false;
        };
        let picked = menu.rows.swap_remove(self.composer.selected);
        // A command that is written out is sent with Enter, as always.
        let whole = matches!(picked.pick, Pick::Skill(_)) && picked.label == self.composer.typed;
        if whole && !tab {
            return false;
        }
        self.pick_row(picked.pick, menu.range, window, cx);
        true
    }

    fn close_composer_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.composer_menu(window, cx) else {
            return false;
        };
        let sign = if self.composer.typed.starts_with('/') {
            '/'
        } else {
            '@'
        };
        self.composer.closed = Some((sign, menu.range.start));
        cx.notify();
        true
    }

    /// The message box with its list above it, and the keys that work the list.
    pub(super) fn with_composer_menu(
        &mut self,
        composer: impl IntoElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.show_idea(window, cx);
        let list = self
            .composer_menu(window, cx)
            .map(|menu| self.menu_view(menu, cx));
        div()
            .relative()
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.composer_arrow(true, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.composer_arrow(false, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, key: &Enter, window, cx| {
                if !key.shift && !key.secondary && this.composer_pick(false, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                if this.composer_pick(true, window, cx) || this.take_idea(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.close_composer_menu(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(composer)
            .children(list)
            .into_any_element()
    }

    fn menu_view(&self, menu: Menu, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = self.composer.selected;
        let range = menu.range;
        let rows = menu.rows.into_iter().enumerate().map(|(i, r)| {
            let (pick, range) = (r.pick.clone(), range.clone());
            let saved = match &r.pick {
                Pick::Prompt(name) => Some(name.clone()),
                _ => None,
            };
            div()
                .id(("composer-row", i))
                .flex()
                .items_center()
                .gap_2()
                .h(px(28.))
                .px_2()
                .corners_md()
                .text_sm()
                .cursor_pointer()
                .when(i == selected, |d| d.bg(theme.accent))
                .hover(|d| d.bg(theme.accent))
                .child(
                    Icon::new(r.icon)
                        .with_size(Size::XSmall)
                        .text_color(theme.muted_foreground),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(relative(0.6))
                        .truncate()
                        .child(r.label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(r.detail.replace('\n', " ")),
                )
                .children(saved.map(|name| {
                    icon_button(("prompt-x", i), IconName::X, "Forget this prompt")
                        .xsmall()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_prompt(&name, cx)))
                }))
                // On the press, so the message box keeps the focus.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                        this.pick_row(pick.clone(), range.clone(), window, cx);
                    }),
                )
        });
        let list = div()
            .id("composer-list")
            .occlude()
            .max_h(px(300.))
            .overflow_y_scroll()
            .track_scroll(&self.composer.scroll)
            .p_1()
            .corners_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .children(rows);
        // Over the conversation, so nothing moves while typing.
        deferred(
            div()
                .absolute()
                .bottom(relative(1.))
                .left_0()
                .right_0()
                .pb_1()
                .child(list),
        )
        .into_any_element()
    }
}

pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &AddToChat, window, cx| this.add_to_chat(window, cx)))
        .on_action(cx.listener(|this, _: &FixWithAi, window, cx| this.fix_with_ai(window, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_row_is_found_by_any_of_its_words() {
        assert!(asks_for("", "Git changes"));
        assert!(asks_for("cha", "Git changes"));
        assert!(asks_for("GIT", "Git changes"));
        assert!(asks_for("commit", "git-commit"));
        assert!(!asks_for("it", "Git changes"));
    }

    #[core::prelude::v1::test]
    fn long_text_is_kept_as_a_file() {
        let dir = std::env::temp_dir().join(format!("sennit-context-{}", std::process::id()));
        let path = keep(&dir, "git-changes.diff", "+a\n").unwrap();
        assert_eq!(path.extension().unwrap(), "diff");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "+a\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
