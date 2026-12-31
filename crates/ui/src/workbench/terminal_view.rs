//! The terminal pane: drawing the screen, keyboard, mouse, scrolling, copy and paste.
use super::Workbench;
use crate::colors::TermColors;
use crate::shape::Corners as _;
use crate::term_split::drop_spot;
use crate::terminal_keys::{keystroke_bytes, mouse_bytes, MouseEvent};
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::Path;
use std::time::Duration;
use terminal::{Color, MouseMode, Snapshot, SpawnOptions, Style, Terminal};

/// How long the first size of a new pane has to rest before its shell starts: the window may
/// still be settling when the app opens with a terminal.
const SIZE_RESTS: Duration = Duration::from_millis(60);
/// A shell nobody looks at yet starts after this long all the same.
const START_ANYWAY: Duration = Duration::from_secs(1);

/// A selection in visible-screen cells (row, column).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Selection {
    anchor: (u16, u16),
    head: (u16, u16),
}

impl Selection {
    fn ordered(&self) -> ((u16, u16), (u16, u16)) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    fn contains(&self, row: u16, col: u16) -> bool {
        let (s, e) = self.ordered();
        (row, col) >= s && (row, col) <= e
    }
}

/// One match of a scrollback search: history line, first column (in characters) and length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TermMatch {
    line: usize,
    col: usize,
    len: usize,
}

/// The search bar's state for the active terminal.
#[derive(Default)]
pub(crate) struct TermSearch {
    matches: Vec<TermMatch>,
    current: usize,
}

/// Every case-insensitive, non-overlapping occurrence of `query` in `lines` (at most 1000).
fn find_matches(lines: &[String], query: &str) -> Vec<TermMatch> {
    let mut out = Vec::new();
    if query.is_empty() {
        return out;
    }
    for (line, text) in lines.iter().enumerate() {
        // Ranges in the original text: lowercasing can change how many characters a line
        // has, so columns are never counted on a lowercased copy.
        for range in crate::workspace::match_ranges(text, query) {
            out.push(TermMatch {
                line,
                col: text[..range.start].chars().count(),
                len: text[range].chars().count(),
            });
            if out.len() >= 1000 {
                return out;
            }
        }
    }
    out
}

pub(crate) struct TerminalPane {
    /// Stable number, so tabs keep their order when switching.
    id: u64,
    title: String,
    /// The ssh host this session is connected to (`None` for a local shell).
    pub(crate) host: Option<String>,
    /// The mouse button being reported to the program, and the last cell reported.
    mouse_button: Option<u8>,
    last_mouse_cell: Option<(u16, u16)>,
    pub(super) term: Terminal,
    focus: FocusHandle,
    /// Grid area in window coordinates (set while painting).
    bounds: Bounds<Pixels>,
    /// Cell width and height in pixels.
    cell: (f32, f32),
    /// Current size in (rows, columns).
    size: (u16, u16),
    /// Its size on screen is known, and the shell starts in a moment (or has).
    measured: bool,
    selection: Option<Selection>,
    dragging: bool,
    _task: Task<()>,
}

impl TerminalPane {
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// Types a line into the shell (used by the developer startup aid).
    #[cfg(debug_assertions)]
    pub(crate) fn write_line(&self, line: &str) {
        self.term.write(format!("{line}\n").as_bytes());
    }
}

/// How often, and how many times, to look whether a new shell shows its prompt.
const PROMPT_CHECK: Duration = Duration::from_millis(150);
const PROMPT_CHECKS: usize = 20;

// ---- pure helpers (tested below) ----

#[derive(Debug, Clone, Copy, PartialEq)]
enum Clip {
    Copy,
    Paste,
}

/// Whether a key always copies or pastes, on the system `os` (as in `std::env::consts::OS`).
/// The user can choose one more key for pasting (`PasteInTerminal`).
fn clip_key(k: &Keystroke, os: &str) -> Option<Clip> {
    let m = &k.modifiers;
    let held = (m.control, m.shift, m.platform, m.alt);
    match (k.key.as_str(), held) {
        ("c", (true, true, false, false)) => Some(Clip::Copy),
        ("v", (true, true, false, false)) => Some(Clip::Paste),
        ("insert", (true, false, false, false)) => Some(Clip::Copy),
        ("insert", (false, true, false, false)) => Some(Clip::Paste),
        ("c", (false, false, true, false)) if os == "macos" => Some(Clip::Copy),
        _ => None,
    }
}

/// What a paste sends to the program. Line ends become Enter (`\r`). Escape characters are
/// removed: pasted text must never be able to end a bracketed paste early (`ESC[201~`) and
/// have the rest run as typed commands, nor send other control sequences.
fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let clean: String = text
        .replace("\r\n", "\r")
        .replace('\n', "\r")
        .chars()
        .filter(|c| *c != '\x1b' && *c != '\u{9b}')
        .collect();
    if bracketed {
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        clean.into_bytes()
    }
}

/// A run of cells sharing one look.
#[derive(Debug, Clone, PartialEq)]
struct Span {
    text: String,
    cells: u16,
    fg: u32,
    bg: Option<u32>,
    bold: bool,
    italic: bool,
    underline: bool,
}

fn indexed_color(i: u8, colors: &TermColors) -> u32 {
    match i {
        0..=15 => colors.ansi[i as usize],
        16..=231 => {
            let n = i - 16;
            let lvl = |v: u8| -> u32 { [0u32, 95, 135, 175, 215, 255][v as usize] };
            (lvl(n / 36) << 16) | (lvl(n % 36 / 6) << 8) | lvl(n % 6)
        }
        232..=255 => {
            let g = 8 + 10 * u32::from(i - 232);
            (g << 16) | (g << 8) | g
        }
    }
}

fn color_value(c: Color, default: u32, colors: &TermColors) -> u32 {
    match c {
        Color::Default => default,
        Color::Indexed(i) => indexed_color(i, colors),
        Color::Rgb(r, g, b) => (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b),
    }
}

/// Dims a color toward the background (for the "faint" attribute).
fn dim(c: u32, back: u32) -> u32 {
    let mix = |fg: u32, bg: u32| (fg * 6 + bg * 4) / 10;
    let ch = |shift: u32| mix((c >> shift) & 0xff, (back >> shift) & 0xff) << shift;
    ch(16) | ch(8) | ch(0)
}

fn resolve(style: &Style, selected: bool, colors: &TermColors) -> (u32, Option<u32>) {
    let mut fg = color_value(style.fg, colors.fg, colors);
    let mut bg = match style.bg {
        Color::Default => None,
        other => Some(color_value(other, colors.bg, colors)),
    };
    if style.inverse {
        let new_fg = bg.unwrap_or(colors.bg);
        bg = Some(fg);
        fg = new_fg;
    }
    if style.dim {
        fg = dim(fg, colors.bg);
    }
    if selected {
        bg = Some(colors.selection);
    }
    (fg, bg)
}

fn build_rows(
    snap: &Snapshot,
    selection: Option<Selection>,
    colors: &TermColors,
) -> Vec<Vec<Span>> {
    snap.rows
        .iter()
        .enumerate()
        .map(|(r, row)| {
            let mut spans: Vec<Span> = Vec::new();
            for (c, cell) in row.iter().enumerate() {
                if cell.continuation {
                    // The wide cell before it already accounts for both columns.
                    continue;
                }
                let selected = selection.is_some_and(|s| s.contains(r as u16, c as u16));
                let (fg, bg) = resolve(&cell.style, selected, colors);
                let text = if cell.text.is_empty() {
                    " "
                } else {
                    cell.text.as_str()
                };
                let width: u16 = if cell.wide { 2 } else { 1 };
                match spans.last_mut() {
                    Some(last)
                        if last.fg == fg
                            && last.bg == bg
                            && last.bold == cell.style.bold
                            && last.italic == cell.style.italic
                            && last.underline == cell.style.underline =>
                    {
                        last.text.push_str(text);
                        last.cells += width;
                    }
                    _ => spans.push(Span {
                        text: text.to_string(),
                        cells: width,
                        fg,
                        bg,
                        bold: cell.style.bold,
                        italic: cell.style.italic,
                        underline: cell.style.underline,
                    }),
                }
            }
            spans
        })
        .collect()
}

fn hsla_of(rgb: u32) -> Hsla {
    rgb_to_hsla(rgb)
}

fn rgb_to_hsla(rgb: u32) -> Hsla {
    gpui_kit::rgb(rgb).into()
}

// ---- the pane ----

impl Workbench {
    pub(crate) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.end_zen() && self.show_terminal && self.terminal.is_some() {
            self.focus_active_terminal(window, cx);
            cx.notify();
            return;
        }
        if self.terminal.is_none() {
            self.start_terminal(window, cx);
            self.show_terminal = self.terminal.is_some();
        } else {
            self.show_terminal = !self.show_terminal;
        }
        if self.show_terminal {
            if let Some(p) = &self.terminal {
                p.focus.focus(window, cx);
            }
        }
        cx.notify();
    }

    /// Starts a fresh shell in the active tab's place (or the first tab).
    pub(crate) fn start_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // In a remote folder the shell is an ssh session opened in that folder.
        let command = self.remote.as_ref().map(|r| {
            let dir = self
                .pending_cwd
                .as_ref()
                .or(self.workspace.as_ref())
                .map(|w| w.to_string_lossy().into_owned());
            let _ = std::fs::create_dir_all(remote::control_dir(&self.root));
            r.terminal_command(dir.as_deref())
        });
        let host = self.remote.as_ref().map(|r| r.label());
        self.start_terminal_with(command, host, Vec::new(), window, cx);
    }

    /// Like `start_terminal`, but runs `command` (program + args) instead of the shell.
    pub(crate) fn start_terminal_with(
        &mut self,
        command: Option<Vec<String>>,
        host: Option<String>,
        env: Vec<(String, std::ffi::OsString)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A remote workspace path does not exist locally; the local process starts in $HOME.
        let cwd = match (
            self.pending_cwd.as_ref().or(self.workspace.as_ref()),
            &self.remote,
        ) {
            (Some(w), None) => Some(w.clone()),
            _ => std::env::home_dir(),
        };
        // A shell chosen in the settings replaces the login shell for local sessions.
        let shell = self.settings.text("terminal_shell");
        let shell = shell.trim();
        let command = command.or_else(|| {
            (!shell.is_empty() && Path::new(shell).is_file()).then(|| vec![shell.to_string()])
        });
        let title = match &host {
            Some(h) => h.clone(),
            None => command
                .as_ref()
                .and_then(|c| c.first().cloned())
                .or_else(|| std::env::var("SHELL").ok())
                .and_then(|s| s.rsplit('/').next().map(str::to_owned))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "shell".into()),
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        // The shell itself starts once the pane knows its size (`on_terminal_bounds`).
        let opened = Terminal::open(
            SpawnOptions {
                rows: 24,
                cols: 80,
                cwd,
                command,
                scrollback: Some(self.settings.int("terminal_scrollback") as usize),
                env,
            },
            move || {
                let _ = tx.send(());
            },
        );
        match opened {
            Ok(term) => {
                let task = cx.spawn_in(window, async move |this, cx| {
                    while rx.recv().await.is_some() {
                        // Coalesce bursts of output into one redraw.
                        while rx.try_recv().is_ok() {}
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                });
                self.next_term_id += 1;
                self.term_search = None;
                self.terminal = Some(TerminalPane {
                    id: self.next_term_id,
                    title,
                    host,
                    mouse_button: None,
                    last_mouse_cell: None,
                    term,
                    focus: cx.focus_handle(),
                    bounds: Bounds::default(),
                    cell: (8.0, 18.0),
                    size: (24, 80),
                    measured: false,
                    selection: None,
                    dragging: false,
                    _task: task,
                });
                self.start_shell_after(START_ANYWAY, self.next_term_id, window, cx);
            }
            Err(e) => {
                self.notice = format!("Could not start a terminal: {e}");
            }
        }
        cx.notify();
    }

    /// Runs the program of pane `id` after `wait`, unless it runs already.
    fn start_shell_after(
        &self,
        wait: Duration,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update_in(cx, |this, window, cx| {
                let started = this.pane_mut(id).map(|p| p.term.start());
                if let Some(Err(e)) = started {
                    this.close_terminal(id, window, cx);
                    this.notice = format!("Could not start a terminal: {e}");
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens a new tab with a shell; the current tab stays alive in the background.
    pub(crate) fn new_terminal_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.park_active_terminal();
        self.start_terminal(window, cx);
        self.terminal_activated(from);
        self.show_terminal = self.terminal.is_some();
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    /// Runs `command` in a new tab and shows and focuses the terminal pane.
    pub(crate) fn run_in_terminal(
        &mut self,
        command: Vec<String>,
        host: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_in_terminal_with_env(command, host, Vec::new(), window, cx);
    }

    /// Runs a command of the agent again, typed into a new terminal in the chat's folder.
    pub(super) fn run_call_again(
        &mut self,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(Err(why)) = self.current.map(|id| self.files_of(id)) {
            self.info_notice = why;
            cx.notify();
            return;
        }
        if self.remote.is_none() {
            self.pending_cwd = Some(self.shown_chat_dir()).filter(|d| d.is_dir());
        }
        self.new_terminal_tab(window, cx);
        self.pending_cwd = None;
        let Some(id) = self.terminal.as_ref().map(|p| p.id) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            // Typed before the shell shows its prompt, it would be there twice.
            for _ in 0..PROMPT_CHECKS {
                cx.background_executor().timer(PROMPT_CHECK).await;
                let ready = this.update(cx, |this, _| {
                    let pane = this.pane_mut(id)?;
                    let rows = pane.term.snapshot().rows;
                    let mut cells = rows.iter().flatten();
                    Some(cells.any(|c| !c.text.trim().is_empty()))
                });
                match ready {
                    Ok(Some(false)) => {}
                    Ok(Some(true)) => break,
                    _ => return,
                }
            }
            cx.background_executor().timer(PROMPT_CHECK).await;
            this.update(cx, |this, _| {
                if let Some(pane) = this.pane_mut(id) {
                    let typed = command.trim_end().replace('\n', "\r");
                    pane.term.write(format!("{typed}\r").as_bytes());
                }
            })
            .ok();
        })
        .detach();
    }

    /// `run_in_terminal` with extra environment variables for the command.
    pub(crate) fn run_in_terminal_with_env(
        &mut self,
        command: Vec<String>,
        host: String,
        env: Vec<(String, std::ffi::OsString)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let from = self.park_active_terminal();
        self.start_terminal_with(Some(command), Some(host), env, window, cx);
        self.terminal_activated(from);
        self.show_terminal = self.terminal.is_some();
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    /// Restarts the active tab in place (it keeps its position among the tabs).
    pub(crate) fn restart_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keep_id = self.terminal.as_ref().map(|p| p.id);
        self.terminal = None;
        self.start_terminal(window, cx);
        if let (Some(id), Some(p)) = (keep_id, self.terminal.as_mut()) {
            p.id = id;
        }
        self.show_terminal = self.terminal.is_some();
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    fn focus_active_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_zen();
        if let Some(p) = &self.terminal {
            p.focus.focus(window, cx);
        }
    }

    /// Moves the active session into the background list (it keeps running).
    fn park_active_terminal(&mut self) -> Option<u64> {
        let p = self.terminal.take()?;
        let id = p.id;
        self.term_tabs.push(p);
        Some(id)
    }

    /// The active tab is another one than `from` now: it is shown in that one's place unless
    /// it was on screen already.
    fn terminal_activated(&mut self, from: Option<u64>) {
        if let (Some(from), Some(p)) = (from, &self.terminal) {
            self.term_split.activated(from, p.id);
        }
    }

    /// All tabs in the order shown (see `terminal_order`) as (id, title, is_active).
    fn terminal_tab_list(&self) -> Vec<(u64, String, bool)> {
        let active = self.terminal.as_ref().map(|p| p.id);
        self.terminal_order()
            .into_iter()
            .filter_map(|id| {
                let p = self
                    .terminal
                    .iter()
                    .chain(self.term_tabs.iter())
                    .find(|p| p.id == id)?;
                Some((id, p.title.clone(), Some(id) == active))
            })
            .collect()
    }

    pub(crate) fn switch_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal.as_ref().is_some_and(|p| p.id == id) {
            return;
        }
        let Some(pos) = self.term_tabs.iter().position(|p| p.id == id) else {
            return;
        };
        let next = self.term_tabs.remove(pos);
        let from = self.park_active_terminal();
        self.terminal = Some(next);
        self.terminal_activated(from);
        self.term_search = None;
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    /// Switches to the next (`1`) or previous (`-1`) tab.
    fn cycle_terminal(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = self.terminal_tab_list();
        let Some(i) = tabs.iter().position(|t| t.2) else {
            return;
        };
        let n = tabs.len() as isize;
        let next = ((i as isize + step).rem_euclid(n)) as usize;
        self.switch_terminal(tabs[next].0, window, cx);
    }

    /// Closes a tab (its program is stopped). Closing the last one hides the pane.
    pub(crate) fn close_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let neighbour = self.term_split.closed(id);
        if self.terminal.as_ref().is_some_and(|p| p.id == id) {
            let partner = neighbour.and_then(|s| self.term_tabs.iter().position(|p| p.id == s));
            self.terminal = match partner {
                Some(pos) => Some(self.term_tabs.remove(pos)),
                None => self.term_tabs.pop(),
            };
            self.term_search = None;
            self.focus_active_terminal(window, cx);
        } else {
            self.term_tabs.retain(|p| p.id != id);
        }
        if self.terminal.is_none() {
            self.show_terminal = false;
        }
        cx.notify();
    }

    /// Stops every terminal session connected to `host` (e.g. when it is disconnected).
    pub(crate) fn close_terminals_for_host(&mut self, host: &str) {
        let there = |p: &&TerminalPane| p.host.as_deref() == Some(host);
        let mut neighbour = None;
        for p in self.term_tabs.iter().chain(&self.terminal).filter(there) {
            neighbour = self.term_split.closed(p.id);
        }
        self.term_tabs.retain(|p| p.host.as_deref() != Some(host));
        if self.terminal.as_ref().is_some_and(|p| there(&p)) {
            // `neighbour` is the active one's, which was closed last.
            let at = neighbour.and_then(|id| self.term_tabs.iter().position(|p| p.id == id));
            self.terminal = match at {
                Some(i) => Some(self.term_tabs.remove(i)),
                None => self.term_tabs.pop(),
            };
            self.term_search = None;
        }
        if self.terminal.is_none() {
            self.show_terminal = false;
        }
    }

    pub(crate) fn has_terminal_for(&self, host: &str) -> bool {
        self.terminal
            .iter()
            .chain(self.term_tabs.iter())
            .any(|p| p.host.as_deref() == Some(host))
    }

    // ---- search in the scrollback ----

    pub(crate) fn open_term_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal.is_none() {
            return;
        }
        self.term_search = Some(TermSearch::default());
        self.term_search_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn close_term_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.term_search = None;
        if let Some(p) = self.terminal.as_mut() {
            p.selection = None;
        }
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    /// Re-runs the search for the text in the search box and jumps to the newest match.
    pub(crate) fn run_term_search(&mut self, cx: &mut Context<Self>) {
        let query = self.term_search_input.read(cx).value().to_string();
        let (Some(p), Some(search)) = (self.terminal.as_ref(), self.term_search.as_mut()) else {
            return;
        };
        search.matches = find_matches(&p.term.history_lines(), &query);
        search.current = search.matches.len().saturating_sub(1);
        self.show_term_match();
        cx.notify();
    }

    pub(crate) fn step_term_search(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(search) = self.term_search.as_mut() else {
            return;
        };
        let n = search.matches.len();
        if n == 0 {
            return;
        }
        search.current = if forward {
            (search.current + 1) % n
        } else {
            (search.current + n - 1) % n
        };
        self.show_term_match();
        cx.notify();
    }

    /// Scrolls the current match into the middle of the view and marks it.
    fn show_term_match(&mut self) {
        let (Some(p), Some(search)) = (self.terminal.as_mut(), self.term_search.as_ref()) else {
            return;
        };
        let Some(m) = search.matches.get(search.current).copied() else {
            p.selection = None;
            return;
        };
        let rows = p.size.0 as usize;
        let hist = p.term.history_len();
        let top = m.line.saturating_sub(rows / 2).min(hist);
        let offset = p.term.scroll_to(hist - top);
        let first_visible = hist - offset;
        if let Some(row) = m.line.checked_sub(first_visible).filter(|r| *r < rows) {
            let (c0, c1) = (m.col as u16, (m.col + m.len.max(1) - 1) as u16);
            p.selection = Some(Selection {
                anchor: (row as u16, c0),
                head: (row as u16, c1.min(p.size.1.saturating_sub(1))),
            });
        }
    }

    /// The session with this id, active or not.
    fn pane_mut(&mut self, id: u64) -> Option<&mut TerminalPane> {
        self.terminal
            .iter_mut()
            .chain(self.term_tabs.iter_mut())
            .find(|p| p.id == id)
    }

    /// The tabs on screen from left to right, the active one among them.
    fn shown_terminals(&self) -> Vec<u64> {
        let active = self.terminal.as_ref().map(|p| p.id);
        active.map_or_else(Vec::new, |id| self.term_split.shown(id))
    }

    /// Shows a new shell to the right of the active terminal.
    pub(crate) fn split_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old) = self.terminal.as_ref().map(|p| p.id) else {
            return;
        };
        if !self.term_split.has_room(None) {
            return;
        }
        self.park_active_terminal();
        self.start_terminal(window, cx);
        if let Some(new) = self.terminal.as_ref().map(|p| p.id) {
            self.term_split.put(new, old, false);
        } else if let Some(pos) = self.term_tabs.iter().position(|p| p.id == old) {
            // The new shell did not start: put the old one back.
            self.terminal = Some(self.term_tabs.remove(pos));
        }
        self.focus_active_terminal(window, cx);
        cx.notify();
    }

    /// Shows tab `id` on the `left` (or right) of the pane `beside`. The only one on screen
    /// goes to that side itself, and its nearest neighbour in the tab bar fills the other.
    pub(crate) fn split_terminal_with(
        &mut self,
        id: u64,
        beside: u64,
        left: bool,
        cx: &mut Context<Self>,
    ) {
        self.dragging_term = None;
        self.term_split_hint = None;
        let order = self.terminal_order();
        if id != beside {
            self.term_split.put(id, beside, left);
        } else if let Some(i) = order.iter().position(|x| *x == id) {
            let before = i.checked_sub(1).and_then(|j| order.get(j));
            let partner = before.or_else(|| order.get(i + 1));
            if let Some(partner) = partner.filter(|_| !self.term_split.is_split()) {
                self.term_split.put(*partner, id, !left);
            }
        }
        cx.notify();
    }

    fn on_terminal_bounds(
        &mut self,
        id: u64,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.pane_mut(id) else {
            return;
        };
        p.bounds = bounds;
        let (cw, ch) = p.cell;
        if cw <= 0.0 || ch <= 0.0 {
            return;
        }
        let cols = (f32::from(bounds.size.width) / cw).floor() as u16;
        let rows = (f32::from(bounds.size.height) / ch).floor() as u16;
        if cols < 2 || rows < 1 {
            return;
        }
        let first = !std::mem::replace(&mut p.measured, true);
        if (rows, cols) != p.size {
            p.size = (rows, cols);
            p.term.resize(rows, cols);
            cx.notify();
        }
        if first {
            self.start_shell_after(SIZE_RESTS, id, window, cx);
        }
    }

    fn cell_at(p: &TerminalPane, pos: Point<Pixels>) -> (u16, u16) {
        let x = (f32::from(pos.x) - f32::from(p.bounds.origin.x)) / p.cell.0;
        let y = (f32::from(pos.y) - f32::from(p.bounds.origin.y)) / p.cell.1;
        let col = (x.floor().max(0.0) as u16).min(p.size.1.saturating_sub(1));
        let row = (y.floor().max(0.0) as u16).min(p.size.0.saturating_sub(1));
        (row, col)
    }

    /// Sends a mouse report if the program asked for them. Shift always means "select
    /// text here instead". Returns true when the program owns the mouse.
    fn report_mouse(
        p: &mut TerminalPane,
        event: MouseEvent,
        cell: (u16, u16),
        m: Modifiers,
    ) -> bool {
        if m.shift {
            return false;
        }
        let modes = p.term.modes();
        if modes.mouse == MouseMode::Off {
            return false;
        }
        if let Some(bytes) = mouse_bytes(event, cell, (m.shift, m.alt, m.control), modes) {
            p.term.write(&bytes);
        }
        true
    }

    /// Pastes the clipboard's text into the terminal. False if there is none, or nothing runs.
    fn paste_in_terminal(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.terminal.as_ref().filter(|p| !p.term.exited()) else {
            return false;
        };
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            return false;
        };
        p.term.scroll_to_bottom();
        p.term
            .write(&paste_bytes(&text, p.term.modes().bracketed_paste));
        cx.notify();
        true
    }

    fn on_terminal_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.terminal.as_mut() else {
            return;
        };
        let k = &ev.keystroke;
        if p.term.exited() {
            if k.key == "enter" {
                self.restart_terminal(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if k.modifiers.control
            && !k.modifiers.shift
            && matches!(k.key.as_str(), "pageup" | "pagedown")
        {
            self.cycle_terminal(if k.key == "pagedown" { 1 } else { -1 }, window, cx);
            cx.stop_propagation();
            return;
        }
        match clip_key(k, std::env::consts::OS) {
            Some(Clip::Copy) => {
                if let Some(sel) = p.selection {
                    let (s, e) = sel.ordered();
                    let text = p.term.snapshot().text_between(s, e);
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
                cx.stop_propagation();
                return;
            }
            Some(Clip::Paste) => {
                self.paste_in_terminal(cx);
                cx.stop_propagation();
                return;
            }
            None => {}
        }
        if k.modifiers.control && k.modifiers.shift {
            match k.key.as_str() {
                "f" => {
                    self.open_term_search(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "t" => {
                    self.new_terminal_tab(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "w" => {
                    if let Some(id) = self.terminal.as_ref().map(|p| p.id) {
                        self.close_terminal(id, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if let Some(bytes) = keystroke_bytes(k, p.term.modes()) {
            p.term.scroll_to_bottom();
            p.selection = None;
            p.term.write(&bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(crate) fn view_terminal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let me = cx.entity().downgrade();
        // A tab drag that ended over the terminal area without its drop being delivered
        // (a child that blocks the mouse can swallow it) still splits.
        if !cx.has_active_drag() {
            if let (Some(id), Some((beside, left))) =
                (self.dragging_term, self.term_split_hint.take())
            {
                self.split_terminal_with(id, beside, left, cx);
            }
        }
        self.settle_tab_drags(cx);
        let tint = theme.primary.opacity(0.18);
        let split_hint = self.view_split_hint(cx);

        // Measure one monospace cell.
        let font_size = px(self.settings.int("terminal_font_size") as f32);
        let cursor_style = self.settings.text("terminal_cursor");
        let font = gpui_kit::font(theme.mono_font_family.clone());
        let ts = window.text_system();
        let fid = ts.resolve_font(&font);
        let cell_w = ts
            .advance(fid, font_size, 'm')
            .map(|s| f32::from(s.width))
            .unwrap_or(8.0);
        let cell_h = f32::from(
            (font_size * self.settings.int("terminal_line_height") as f32 / 100.).round(),
        );

        let look = Look {
            colors: TermColors::current(cx),
            cell_w,
            cell_h,
            font_size,
            family: theme.mono_font_family.clone(),
            ligatures: self.settings.bool("ligatures"),
            cursor_style,
        };
        let shown = self.shown_terminals();
        for &id in &shown {
            if let Some(p) = self.pane_mut(id) {
                p.cell = (cell_w, cell_h);
            }
        }
        let Some(p) = self.terminal.as_mut() else {
            return div().into_any_element();
        };
        let active_id = p.id;
        let focused = p.focus.is_focused(window);
        let focus = p.focus.clone();
        let layers = pane_layers(p, &look, focused, &theme);

        let body = div()
            .id("terminal-grid")
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&focus)
            .key_context("Terminal")
            .on_action(cx.listener(|this, _: &super::PasteInTerminal, _w, cx| {
                // Without text the program gets the key itself: some then take a picture from
                // the clipboard.
                if !this.paste_in_terminal(cx) {
                    cx.propagate();
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.on_terminal_key(ev, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if let Some(p) = this.terminal.as_mut() {
                        p.focus.focus(window, cx);
                        let cell = Self::cell_at(p, ev.position);
                        if Self::report_mouse(p, MouseEvent::Press(0), cell, ev.modifiers) {
                            p.mouse_button = Some(0);
                            p.selection = None;
                            cx.notify();
                            return;
                        }
                        p.selection = Some(Selection {
                            anchor: cell,
                            head: cell,
                        });
                        p.dragging = true;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _w, cx| {
                if let Some(p) = this.terminal.as_mut() {
                    if p.term.modes().mouse != MouseMode::Off && !ev.modifiers.shift {
                        let cell = Self::cell_at(p, ev.position);
                        if p.last_mouse_cell != Some(cell) {
                            p.last_mouse_cell = Some(cell);
                            let held = p.mouse_button;
                            Self::report_mouse(p, MouseEvent::Motion(held), cell, ev.modifiers);
                        }
                        return;
                    }
                }
                if let Some(p) = this.terminal.as_mut().filter(|p| p.dragging) {
                    let cell = Self::cell_at(p, ev.position);
                    if let Some(sel) = p.selection.as_mut() {
                        if sel.head != cell {
                            sel.head = cell;
                            cx.notify();
                        }
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, _w, cx| {
                    let copy_on_select = this.settings.bool("terminal_copy_on_select");
                    if let Some(p) = this.terminal.as_mut() {
                        if p.mouse_button == Some(0) {
                            p.mouse_button = None;
                            let cell = Self::cell_at(p, ev.position);
                            Self::report_mouse(p, MouseEvent::Release(0), cell, ev.modifiers);
                            cx.notify();
                            return;
                        }
                        p.dragging = false;
                        // A plain click selects nothing.
                        if p.selection.is_some_and(|s| s.anchor == s.head) {
                            p.selection = None;
                        }
                        if let (true, Some(sel)) = (copy_on_select, p.selection) {
                            let (a, b) = sel.ordered();
                            let text = p.term.snapshot().text_between(a, b);
                            if !text.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _w, _cx| {
                    if let Some(p) = this.terminal.as_mut() {
                        let cell = Self::cell_at(p, ev.position);
                        if Self::report_mouse(p, MouseEvent::Press(2), cell, ev.modifiers) {
                            p.mouse_button = Some(2);
                        }
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseUpEvent, _w, _cx| {
                    if let Some(p) = this.terminal.as_mut().filter(|p| p.mouse_button == Some(2)) {
                        p.mouse_button = None;
                        let cell = Self::cell_at(p, ev.position);
                        Self::report_mouse(p, MouseEvent::Release(2), cell, ev.modifiers);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, ev: &MouseDownEvent, _w, _cx| {
                    if let Some(p) = this.terminal.as_mut() {
                        let cell = Self::cell_at(p, ev.position);
                        if Self::report_mouse(p, MouseEvent::Press(1), cell, ev.modifiers) {
                            p.mouse_button = Some(1);
                        }
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, ev: &MouseUpEvent, _w, _cx| {
                    if let Some(p) = this.terminal.as_mut().filter(|p| p.mouse_button == Some(1)) {
                        p.mouse_button = None;
                        let cell = Self::cell_at(p, ev.position);
                        Self::report_mouse(p, MouseEvent::Release(1), cell, ev.modifiers);
                    }
                }),
            )
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _w, cx| {
                let Some(p) = this.terminal.as_mut() else {
                    return;
                };
                let ch = px(p.cell.1);
                let dy = ev.delta.pixel_delta(ch).y;
                let mut lines = (dy / ch).round() as isize;
                if lines == 0 && dy != px(0.) {
                    lines = if dy > px(0.) { 1 } else { -1 };
                }
                if lines == 0 {
                    return;
                }
                // A program that uses the mouse gets the wheel as mouse events.
                let cell = Self::cell_at(p, ev.position);
                let wheel = if lines > 0 {
                    MouseEvent::WheelUp
                } else {
                    MouseEvent::WheelDown
                };
                if p.term.modes().mouse != MouseMode::Off && !ev.modifiers.shift {
                    for _ in 0..lines.unsigned_abs().min(6) {
                        Self::report_mouse(p, wheel, cell, ev.modifiers);
                    }
                    return;
                }
                if p.term.modes().alternate_screen {
                    // Full-screen programs (less, vim) have no scrollback: send arrow keys.
                    let key = if lines > 0 {
                        &b"\x1b[A"[..]
                    } else {
                        &b"\x1b[B"[..]
                    };
                    for _ in 0..lines.unsigned_abs().min(6) {
                        p.term.write(key);
                    }
                } else {
                    p.term.scroll_by(lines);
                }
                cx.notify();
            }))
            .child(bounds_probe(me.clone(), active_id))
            .children(layers);

        let (split, can_split) = (shown.len() > 1, self.term_split.has_room(None));
        // The other panes of a split: drawn the same way; a click makes one the active one.
        let term_colors = TermColors::current(cx);
        let mut body = Some(body.into_any_element());
        let mut area = div().size_full().flex();
        for (i, &id) in shown.iter().enumerate() {
            if i > 0 {
                area = area.child(div().w(px(1.)).h_full().mx_1().bg(theme.border));
            }
            let pane = if id == active_id {
                body.take()
            } else {
                let p = self.term_tabs.iter().find(|p| p.id == id);
                p.map(|p| {
                    let layers = pane_layers(p, &look, false, &theme);
                    div()
                        .id(("terminal-split", id as usize))
                        .relative()
                        .size_full()
                        .overflow_hidden()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.switch_terminal(id, window, cx)
                            }),
                        )
                        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _w, cx| {
                            if let Some(p) = this.pane_mut(id) {
                                let ch = px(p.cell.1);
                                let lines = (ev.delta.pixel_delta(ch).y / ch).round() as isize;
                                if lines != 0 && !p.term.modes().alternate_screen {
                                    p.term.scroll_by(lines);
                                    cx.notify();
                                }
                            }
                        }))
                        .child(bounds_probe(me.clone(), id))
                        .children(layers)
                        .into_any_element()
                })
            };
            area = area.child(div().flex_1().min_w_0().h_full().children(pane));
        }

        self.panel_edge(
            div().size_full().flex().flex_col(),
            crate::layout::Panel::Terminal,
        )
        .bg(hsla_of(term_colors.bg).opacity(if term_colors.see_through {
            crate::colors::GLASS
        } else {
            1.
        }))
        .border_color(theme.border)
        .child({
            let mut strip = div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1()
                .overflow_hidden();
            for (id, title, active) in self.terminal_tab_list() {
                let ids = (id as usize) * 10;
                let shown = shown.contains(&id);
                let lifted = self.dragging_term == Some(id);
                let me = cx.entity().downgrade();
                strip = strip.child(
                    div()
                        .id(("term-tab", id as usize))
                        .flex()
                        .items_center()
                        .gap_1()
                        .h(px(22.))
                        .pl_2()
                        .pr_0p5()
                        .corners_md()
                        .text_xs()
                        .cursor_pointer()
                        .when(active, |d| {
                            d.bg(theme.list_active).text_color(theme.foreground)
                        })
                        .when(!active && shown, |d| {
                            d.bg(theme.list_hover).text_color(theme.foreground)
                        })
                        .when(!shown, |d| {
                            d.text_color(theme.muted_foreground)
                                .hover(|d| d.bg(theme.list_hover))
                        })
                        // Drag a tab onto another one to put it in that slot. Only the
                        // terminal's own tab bar accepts it.
                        .when(lifted, |d| d.opacity(0.45))
                        .on_drag(
                            super::tab_drag::DraggedTermTab {
                                id,
                                title: title.clone(),
                            },
                            move |d, grab, _, cx| {
                                me.update(cx, |this, cx| {
                                    this.dragging_term = Some(d.id);
                                    cx.notify();
                                })
                                .ok();
                                cx.new(|_| super::tab_drag::TabGhost(d.title.clone(), grab))
                            },
                        )
                        .drag_over::<super::tab_drag::DraggedTermTab>(move |s, d, _, _| {
                            if d.id == id {
                                s
                            } else {
                                s.bg(tint)
                            }
                        })
                        .on_drop(cx.listener(
                            move |this, d: &super::tab_drag::DraggedTermTab, _w, cx| {
                                this.move_terminal_tab(d.id, Some(id), cx)
                            },
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.switch_terminal(id, window, cx)
                        }))
                        .on_mouse_up(
                            MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_terminal(id, window, cx)
                            }),
                        )
                        .child(title)
                        .child(
                            crate::widgets::icon_button(
                                ("term-close", ids),
                                gpui_kit::assets::IconName::X,
                                "Close terminal",
                            )
                            .xsmall()
                            .on_click(cx.listener(
                                move |this, _, window, cx| this.close_terminal(id, window, cx),
                            )),
                        ),
                );
            }
            div()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .child(
                    strip.child(
                        // Empty space after the last tab: dropping there moves it last.
                        div()
                            .id("term-tabs-end")
                            .flex_1()
                            .min_w(px(24.))
                            .h(px(22.))
                            .corners_md()
                            .drag_over::<super::tab_drag::DraggedTermTab>(move |s, _, _, _| {
                                s.bg(tint)
                            })
                            .on_drop(cx.listener(
                                |this, d: &super::tab_drag::DraggedTermTab, _w, cx| {
                                    this.move_terminal_tab(d.id, None, cx)
                                },
                            )),
                    ),
                )
                // First, so that the others stay under the pointer.
                .when(split, |d| {
                    d.child(
                        crate::widgets::icon_button(
                            "term-unsplit",
                            gpui_kit::assets::IconName::Square,
                            "End the split: the others stay as tabs",
                        )
                        .on_click(cx.listener(|this, _, _w, cx| {
                            this.term_split.end();
                            cx.notify();
                        })),
                    )
                })
                .child(
                    crate::widgets::icon_button(
                        "term-new",
                        gpui_kit::assets::IconName::Plus,
                        "New terminal (Ctrl+Shift+T)",
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.new_terminal_tab(window, cx))),
                )
                .child(
                    crate::widgets::icon_button(
                        "term-split",
                        gpui_kit::assets::IconName::PanelRight,
                        if can_split {
                            "Split: another terminal side by side"
                        } else {
                            "No room for another terminal side by side"
                        },
                    )
                    .disabled(!can_split)
                    .on_click(cx.listener(|this, _, window, cx| this.split_terminal(window, cx))),
                )
                .child(
                    crate::widgets::icon_button(
                        "term-find",
                        gpui_kit::assets::IconName::Search,
                        "Search the output (Ctrl+Shift+F)",
                    )
                    .selected(self.term_search.is_some())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.term_search.is_some() {
                            this.close_term_search(window, cx);
                        } else {
                            this.open_term_search(window, cx);
                        }
                    })),
                )
                .child(
                    Button::new("term-hide")
                        .ghost()
                        .xsmall()
                        .label("Hide")
                        .on_click(cx.listener(|this, _, _w, cx| {
                            this.show_terminal = false;
                            cx.notify();
                        })),
                )
        })
        .children(self.term_search.as_ref().map(|search| {
            let status = if search.matches.is_empty() {
                if self.term_search_input.read(cx).value().is_empty() {
                    String::new()
                } else {
                    "No matches".to_string()
                }
            } else {
                format!("{} of {}", search.current + 1, search.matches.len())
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .pb_1()
                .child(div().flex_1().child(Input::new(&self.term_search_input)))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .min_w(px(64.))
                        .child(status),
                )
                .child(
                    crate::widgets::icon_button(
                        "term-prev",
                        gpui_kit::assets::IconName::ChevronUp,
                        "Previous match",
                    )
                    .on_click(cx.listener(|this, _, _w, cx| this.step_term_search(false, cx))),
                )
                .child(
                    crate::widgets::icon_button(
                        "term-next",
                        gpui_kit::assets::IconName::ChevronDown,
                        "Next match",
                    )
                    .on_click(cx.listener(|this, _, _w, cx| this.step_term_search(true, cx))),
                )
                .child(
                    crate::widgets::icon_button(
                        "term-find-close",
                        gpui_kit::assets::IconName::X,
                        "Close search",
                    )
                    .on_click(
                        cx.listener(|this, _, window, cx| this.close_term_search(window, cx)),
                    ),
                )
        }))
        .child(
            div().flex_1().min_h_0().px_2().pb_1().child(
                // Drop a terminal tab on the left or right half to split with it.
                div()
                    .id("term-area")
                    .relative()
                    .size_full()
                    .child(area)
                    .on_drag_move(cx.listener(
                        |this, e: &DragMoveEvent<super::tab_drag::DraggedTermTab>, _w, cx| {
                            let p = e.event.position;
                            let dragged = e.drag(cx).id;
                            let shown = this.shown_terminals();
                            let over = e.bounds.contains(&p).then(|| {
                                let (i, left) = drop_spot(
                                    f32::from(p.x),
                                    f32::from(e.bounds.origin.x),
                                    f32::from(e.bounds.size.width),
                                    shown.len(),
                                );
                                Some((*shown.get(i)?, left))
                            });
                            let hint = over.flatten().filter(|(beside, _)| {
                                if *beside == dragged {
                                    // The only one on screen makes room for a neighbour.
                                    shown.len() == 1 && !this.term_tabs.is_empty()
                                } else {
                                    this.term_split.has_room(Some(dragged))
                                }
                            });
                            this.term_area = e.bounds;
                            if hint != this.term_split_hint {
                                this.term_split_hint = hint;
                                cx.notify();
                            }
                        },
                    ))
                    .on_drop(
                        cx.listener(|this, d: &super::tab_drag::DraggedTermTab, _w, cx| {
                            if let Some((beside, left)) = this.term_split_hint {
                                this.split_terminal_with(d.id, beside, left, cx);
                            }
                        }),
                    )
                    .children(split_hint),
            ),
        )
        .into_any_element()
    }
}

impl Workbench {
    /// The rounded outline over the half of a pane that a dragged terminal tab would take.
    fn view_split_hint(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !cx.has_active_drag() || self.dragging_term.is_none() {
            self.term_split_hint = None;
            return None;
        }
        let (beside, left) = self.term_split_hint?;
        let shown = self.shown_terminals();
        let at = shown.iter().position(|id| *id == beside)? as f32;
        let theme = cx.theme().clone();
        let hi = theme.primary;
        let w = f32::from(self.term_area.size.width) / shown.len() as f32;
        let h = f32::from(self.term_area.size.height);
        const INSET: f32 = 4.;
        let half = (w / 2. - INSET * 1.5).max(0.);
        let x0 = w * at + if left { INSET } else { w / 2. + INSET / 2. };
        Some(
            div()
                .absolute()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .border_2()
                .border_color(hi)
                .bg(hi.opacity(0.08))
                .child(
                    div()
                        .px_2p5()
                        .py_1()
                        .rounded_full()
                        .bg(hi)
                        .text_color(theme.primary_foreground)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .shadow_md()
                        .child(if left { "Split left" } else { "Split right" }),
                )
                .with_animation(
                    SharedString::from(format!("term-split-{beside}-{left}")),
                    Animation::new(std::time::Duration::from_millis(200))
                        .with_easing(ease_out_quint()),
                    move |d, t| {
                        let grow = 10. * (1. - t);
                        d.left(px(x0 + grow))
                            .top(px(INSET + grow))
                            .w(px((half - 2. * grow).max(0.)))
                            .h(px((h - 2. * INSET - 2. * grow).max(0.)))
                            .opacity(t)
                    },
                )
                .into_any_element(),
        )
    }
}

/// How terminal text is drawn (the same for every pane of a split).
struct Look {
    cell_w: f32,
    cell_h: f32,
    font_size: Pixels,
    family: SharedString,
    ligatures: bool,
    cursor_style: String,
    colors: TermColors,
}

/// Reports a pane's grid area while painting, so its size follows the layout.
fn bounds_probe(me: WeakEntity<Workbench>, id: u64) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            me.update(cx, |this, cx| {
                this.on_terminal_bounds(id, bounds, window, cx)
            })
            .ok();
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// The text grid, cursor and status badges of one session.
fn pane_layers(p: &TerminalPane, look: &Look, focused: bool, theme: &Theme) -> Vec<AnyElement> {
    let (cell_w, cell_h) = (look.cell_w, look.cell_h);
    let snap = p.term.snapshot();
    let exited = p.term.exited();
    let rows = build_rows(&snap, p.selection, &look.colors);
    let scrolled = snap.scrolled;
    let cursor = snap.cursor_visible.then_some(snap.cursor);

    let mut grid = div()
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .flex()
        .flex_col()
        .font_family(look.family.clone())
        .text_size(look.font_size)
        .line_height(px(cell_h))
        .when(!look.ligatures, |d| {
            d.font_features(FontFeatures::disable_ligatures())
        });
    for row in rows {
        grid = grid.child(
            div()
                .flex()
                .h(px(cell_h))
                .w_full()
                .overflow_hidden()
                .children(row.into_iter().map(|s| {
                    div()
                        .flex_none()
                        .h(px(cell_h))
                        .w(px(cell_w * f32::from(s.cells)))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(hsla_of(s.fg))
                        .when_some(s.bg, |d, bg| d.bg(hsla_of(bg)))
                        .when(s.bold, |d| d.font_weight(FontWeight::BOLD))
                        .when(s.italic, |d| d.italic())
                        .when(s.underline, |d| d.underline())
                        .child(s.text)
                })),
        );
    }
    let mut layers = vec![grid.into_any_element()];
    if let Some((r, c)) = cursor {
        let (w, h, dy) = match look.cursor_style.as_str() {
            "bar" => (2.0, cell_h, 0.0),
            "underline" => (cell_w, 2.0, cell_h - 2.0),
            _ => (cell_w, cell_h, 0.0),
        };
        layers.push(
            div()
                .absolute()
                .left(px(c as f32 * cell_w))
                .top(px(r as f32 * cell_h + dy))
                .w(px(w))
                .h(px(h))
                .when(focused, |d| d.bg(hsla_of(look.colors.cursor)).opacity(0.75))
                .when(!focused, |d| {
                    d.border_1().border_color(hsla_of(look.colors.cursor))
                })
                .into_any_element(),
        );
    }
    if scrolled > 0 {
        layers.push(
            div()
                .absolute()
                .right_2()
                .top_1()
                .px_2()
                .py_0p5()
                .corners_md()
                .bg(theme.secondary)
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("scrolled back {scrolled} lines"))
                .into_any_element(),
        );
    }
    if exited {
        layers.push(
            div()
                .absolute()
                .bottom_2()
                .left_2()
                .px_2()
                .py_1()
                .corners_md()
                .bg(theme.secondary)
                .text_sm()
                .text_color(theme.warning)
                .child("Process exited. Press Enter to start a new shell.")
                .into_any_element(),
        );
    }
    layers
}

#[cfg(test)]
mod tests {
    use super::*;
    use terminal::Cell;

    #[core::prelude::v1::test]
    fn pasted_text_cannot_end_a_bracketed_paste() {
        let evil = "ls\x1b[201~\nrm -rf ~\n";
        let sent = String::from_utf8(paste_bytes(evil, true)).unwrap();
        assert_eq!(sent, "\x1b[200~ls[201~\rrm -rf ~\r\x1b[201~");
        assert_eq!(sent.matches("\x1b[201~").count(), 1);
        assert_eq!(paste_bytes("a\r\nb", false), b"a\rb");
    }

    #[core::prelude::v1::test]
    fn copy_and_paste_keys_follow_the_system() {
        let on = |keys: &'static str, os: &str| clip_key(&Keystroke::parse(keys).unwrap(), os);
        for os in ["linux", "windows", "macos"] {
            assert_eq!(on("ctrl-shift-v", os), Some(Clip::Paste));
            assert_eq!(on("ctrl-shift-c", os), Some(Clip::Copy));
            assert_eq!(on("shift-insert", os), Some(Clip::Paste));
            // Interrupts the program.
            assert_eq!(on("ctrl-c", os), None);
        }
        assert_eq!(on("cmd-c", "macos"), Some(Clip::Copy));
    }

    #[core::prelude::v1::test]
    fn search_columns_follow_the_original_text() {
        // `İ` lowercases to two characters; the match after it must keep its real column.
        let m = find_matches(&["İx error".to_string()], "ERROR");
        assert_eq!((m[0].col, m[0].len), (3, 5));
    }

    #[core::prelude::v1::test]
    fn finds_matches_case_insensitively_per_line() {
        let lines: Vec<String> = ["Error: boom", "ok", "an ERROR and another error", ""]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let m = find_matches(&lines, "error");
        let got: Vec<_> = m.iter().map(|m| (m.line, m.col, m.len)).collect();
        assert_eq!(got, [(0, 0, 5), (2, 3, 5), (2, 21, 5)]);
        assert!(find_matches(&lines, "").is_empty());
        assert!(find_matches(&lines, "zzz").is_empty());
        // Wide characters before the match count as one column each.
        let wide = vec!["日本 x".to_string()];
        assert_eq!(find_matches(&wide, "x")[0].col, 3);
    }

    fn cell(text: &str, style: Style) -> Cell {
        Cell {
            text: text.into(),
            wide: false,
            continuation: false,
            style,
        }
    }

    fn snap(rows: Vec<Vec<Cell>>) -> Snapshot {
        Snapshot {
            rows,
            cursor: (0, 0),
            cursor_visible: true,
            scrolled: 0,
            history: 0,
        }
    }

    fn look() -> TermColors {
        TermColors::default()
    }

    #[core::prelude::v1::test]
    fn palette_colors() {
        assert_eq!(indexed_color(1, &look()), 0xf0707a);
        assert_eq!(indexed_color(16, &look()), 0x000000);
        assert_eq!(indexed_color(21, &look()), 0x0000ff);
        assert_eq!(indexed_color(196, &look()), 0xff0000);
        assert_eq!(indexed_color(231, &look()), 0xffffff);
        assert_eq!(indexed_color(232, &look()), 0x080808);
        assert_eq!(indexed_color(255, &look()), 0xeeeeee);
    }

    #[core::prelude::v1::test]
    fn inverse_selection_and_dim() {
        let plain = Style::default();
        assert_eq!(resolve(&plain, false, &look()), (look().fg, None));
        assert_eq!(
            resolve(&plain, true, &look()),
            (look().fg, Some(look().selection))
        );
        let inv = Style {
            inverse: true,
            ..Style::default()
        };
        assert_eq!(resolve(&inv, false, &look()), (look().bg, Some(look().fg)));
        let red_bg = Style {
            bg: Color::Indexed(1),
            fg: Color::Rgb(1, 2, 3),
            inverse: true,
            ..Style::default()
        };
        assert_eq!(resolve(&red_bg, false, &look()), (0xf0707a, Some(0x010203)));
        let faint = Style {
            dim: true,
            ..Style::default()
        };
        assert_ne!(resolve(&faint, false, &look()).0, look().fg);
    }

    #[core::prelude::v1::test]
    fn spans_group_by_style_and_count_wide_cells() {
        let red_style = Style {
            fg: Color::Indexed(1),
            ..Style::default()
        };
        let mut wide = cell("日", Style::default());
        wide.wide = true;
        let mut cont = cell("", Style::default());
        cont.continuation = true;
        let rows = vec![vec![
            cell("a", Style::default()),
            cell("b", Style::default()),
            cell("c", red_style),
            cell("", Style::default()),
            wide,
            cont,
        ]];
        let spans = build_rows(&snap(rows), None, &look()).remove(0);
        assert_eq!(spans.len(), 3);
        assert_eq!((spans[0].text.as_str(), spans[0].cells), ("ab", 2));
        assert_eq!((spans[1].text.as_str(), spans[1].fg), ("c", 0xf0707a));
        // blank cell + wide char (2 cells) share the default look.
        assert_eq!((spans[2].text.as_str(), spans[2].cells), (" 日", 3));
    }

    #[core::prelude::v1::test]
    fn selection_highlights_cells_across_rows() {
        let row = || {
            (0..3)
                .map(|_| cell("x", Style::default()))
                .collect::<Vec<_>>()
        };
        let sel = Selection {
            anchor: (1, 1),
            head: (0, 2),
        };
        let rows = build_rows(&snap(vec![row(), row()]), Some(sel), &look());
        // Row 0: col 2 selected; row 1: cols 0..=1 selected.
        assert_eq!(rows[0].iter().map(|s| s.cells).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(rows[0][1].bg, Some(look().selection));
        assert_eq!(rows[1][0].bg, Some(look().selection));
        assert_eq!(rows[1][0].cells, 2);
        assert_eq!(rows[1][1].bg, None);
    }
}
