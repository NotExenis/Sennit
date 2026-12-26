//! Workspace, file tree, tabs and saving.
use super::image_tab::{self, ImageFile};
use super::{EditorConfig, Screen, SidebarMode, Tab, Workbench};
use crate::bridge;
use crate::encoding::Encoding;
use crate::indent::FileStyle;
use crate::workspace::{self, Entry};
use gpui_kit::component::input::{EditorState, InputEvent, Position, TabSize};
use gpui_kit::*;
use std::path::{Path, PathBuf};

/// The active tab index after the tabs at `removed` (indices before removal) are closed, with
/// `len` tabs left: the same tab stays active, or, if it was closed, the one that took its
/// place (the last tab when it was at the end).
pub(crate) fn active_after_removing(active: usize, removed: &[usize], len: usize) -> usize {
    let before = removed.iter().filter(|&&r| r < active).count();
    (active - before).min(len.saturating_sub(1))
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Word wrap is never used on files longer than this (it lays out the whole file at once:
/// about 1 s at 3,000 lines and 10 s at 30,000 in tests).
const WRAP_MAX_LINES: usize = 2_000;
/// Above this many lines folding, indent guides and whitespace marks are switched off too.
const HUGE_FILE_LINES: usize = 20_000;

/// What a file of `lines` lines may use: (word wrap, folding/guides/whitespace marks).
pub(crate) fn size_limits(lines: usize) -> (bool, bool) {
    (lines <= WRAP_MAX_LINES, lines <= HUGE_FILE_LINES)
}

/// Preview clicks closer together than this count as clicking through a list.
const RAPID_CLICK_WINDOW: std::time::Duration = std::time::Duration::from_millis(350);
/// How long a rapid click waits before its editor is built (a newer click cancels it).
const RAPID_CLICK_DELAY: std::time::Duration = std::time::Duration::from_millis(200);

/// Reads a text file locally or from the connected server, with its stamp (remote only).
pub(super) async fn read_text(
    remote: Option<std::sync::Arc<remote::Session>>,
    path: &Path,
) -> Result<(String, Option<remote::FileStamp>), String> {
    match remote {
        Some(r) => {
            let (bytes, stamp) = r
                .read_file(&path.to_string_lossy(), workspace::max_file_bytes())
                .await
                .map_err(|e| e.to_string())?;
            let text =
                String::from_utf8(bytes).map_err(|_| "Not a UTF-8 text file.".to_string())?;
            Ok((text, Some(stamp)))
        }
        None => workspace::load_file(path).await.map(|t| (t, None)),
    }
}

/// A file read for a tab.
pub(crate) enum Opened {
    Text(String, Encoding, FileStyle),
    Image(ImageFile),
}

/// Reads a file for a tab, locally or from the connected server: images by their
/// extension, anything else as text in whichever encoding it is stored in.
pub(super) async fn load_for_tab(
    remote: Option<std::sync::Arc<remote::Session>>,
    path: &Path,
) -> Result<(Opened, Option<remote::FileStamp>), String> {
    let is_local = remote.is_none();
    let (bytes, stamp) = match remote {
        Some(r) => {
            let (bytes, stamp) = r
                .read_file(&path.to_string_lossy(), workspace::max_file_bytes())
                .await
                .map_err(|e| e.to_string())?;
            (bytes, Some(stamp))
        }
        None => (workspace::load_bytes(path).await?, None),
    };
    if image_tab::is_image(path) {
        return image_tab::decode(bytes).map(|f| (Opened::Image(f), stamp));
    }
    let (text, enc) = crate::encoding::decode(&bytes)?;
    let style = if is_local {
        FileStyle::of(path, &text)
    } else {
        crate::indent::detect(&text)
    };
    Ok((Opened::Text(text, enc, style), stamp))
}

/// Which tabs a "close several" command closes.
#[derive(Clone, Copy)]
pub(crate) enum CloseWhich {
    /// All but this one.
    Others(usize),
    /// Those after this one.
    Right(usize),
    /// Those without unsaved edits.
    Saved,
    All,
}

/// The tabs (indices) `which` closes, and those it keeps open for their unsaved edits.
pub(crate) fn tabs_to_close(which: CloseWhich, dirty: &[bool]) -> (Vec<usize>, Vec<usize>) {
    let (kept, close) = (0..dirty.len())
        .filter(|&i| match which {
            CloseWhich::Others(k) => i != k,
            CloseWhich::Right(k) => i > k,
            CloseWhich::Saved | CloseWhich::All => true,
        })
        .partition(|&i| dirty[i]);
    (close, kept)
}

/// Most closed tabs remembered for reopening.
const CLOSED_TABS_MAX: usize = 30;

impl Workbench {
    pub(crate) fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.remote.clone() {
            let start = self
                .workspace
                .as_ref()
                .map(|w| w.to_string_lossy().into_owned())
                .unwrap_or_else(|| "~".into());
            self.open_remote_dialog(session, start, window, cx);
            return;
        }
        self.pick_local_folder(window, cx);
    }

    pub(crate) fn pick_local_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(dir) = paths.into_iter().next() {
                    this.update_in(cx, |this, window, cx| this.set_workspace(dir, window, cx))
                        .ok();
                }
            }
        })
        .detach();
    }

    pub(crate) fn set_workspace(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remote.is_some() && !self.leave_workspace_ok(cx) {
            return;
        }
        let from = self.project();
        self.leave_project(window, cx);
        if self.remote.is_some() {
            self.tabs.clear();
            self.closed_tabs.clear();
            self.active = 0;
            self.remote = None;
            self.mount = None;
            self.remote_lost = false;
            let _ = self.db.set_setting("last_remote", "");
        }
        self.open_local(dir, window, cx);
        self.enter_project(from, window, cx);
        self.lsp_sync(window, cx);
    }

    /// Shows local folder `dir` in the tree. The tabs and chats that belong to it are up to
    /// the caller (see `enter_project`), and so is `lsp_sync` once those are right.
    pub(crate) fn open_local(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.db.set_setting("workspace", &dir.to_string_lossy());
        self.change_recent(|list| crate::recent::push(list, &dir.to_string_lossy()));
        self.tree.clear();
        self.expanded.clear();
        self.expanded.insert(dir.clone());
        self.workspace = Some(dir.clone());
        self.sidebar_to_files();
        self.sidebar_closed = false;
        self.load_dir(dir, window, cx);
        self.tree_selected = None;
        self.git = None;
        self.poll_git(window, cx);
        cx.notify();
    }

    /// Whether tabs may be dropped for a workspace switch (refuses with unsaved edits).
    fn leave_workspace_ok(&mut self, cx: &mut Context<Self>) -> bool {
        if self.tabs.iter().any(|t| t.dirty) {
            self.editor_notice =
                "Save or close the files with unsaved changes before switching folders.".into();
            cx.notify();
            return false;
        }
        true
    }

    /// Shows the Reconnect banner when an error says the connection is gone.
    pub(crate) fn flag_if_lost(&mut self, msg: &str) {
        if self.remote.is_some() && msg.contains("not connected (") {
            self.remote_lost = true;
        }
    }

    /// Opens `dir` on a remote host as the workspace.
    pub(crate) fn set_remote_workspace(
        &mut self,
        session: std::sync::Arc<remote::Session>,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same_host = self
            .remote
            .as_ref()
            .is_some_and(|r| r.label() == session.label());
        if !same_host && !self.leave_workspace_ok(cx) {
            return;
        }
        let from = self.project();
        self.leave_project(window, cx);
        if !same_host {
            self.tabs.clear();
            self.closed_tabs.clear();
            self.active = 0;
            self.pending_close = None;
        }
        if self
            .mount
            .as_ref()
            .is_some_and(|m| m.remote_root != dir || m.label != session.label())
        {
            self.mount = None;
        }
        let _ = self.db.set_setting(
            "last_remote",
            &format!("{}\t{}", session.label(), dir.display()),
        );
        self.remote_lost = false;
        self.remote = Some(session);
        self.tree.clear();
        self.expanded.clear();
        self.expanded.insert(dir.clone());
        self.tree_selected = None;
        self.workspace = Some(dir.clone());
        self.sidebar_to_files();
        self.screen = Screen::Workbench;
        self.editor_notice.clear();
        self.load_dir(dir, window, cx);
        self.enter_project(from, window, cx);
        self.lsp_sync(window, cx);
        self.recover_remote(window, cx);
        cx.notify();
    }

    /// Closes the ssh connection, drops the remote tabs and goes back to the last
    /// local folder. Refused while a tab has unsaved edits.
    pub(crate) fn disconnect_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.is_none() || !self.leave_workspace_ok(cx) {
            return;
        }
        let from = self.project();
        self.leave_project(window, cx);
        let Some(session) = self.remote.take() else {
            return;
        };
        self.mount = None; // unmount before the connection goes away
        self.remote_lost = false;
        let _ = self.db.set_setting("last_remote", "");
        self.tabs.clear();
        self.closed_tabs.clear();
        self.active = 0;
        self.pending_close = None;
        self.overwrite_ok = None;
        self.tree_selected = None;
        self.ssh_status.clear();
        self.close_terminals_for_host(&session.label());
        let last_local = self
            .db
            .get_setting("workspace")
            .ok()
            .flatten()
            .map(PathBuf::from)
            .filter(|p| p.is_dir());
        match last_local {
            Some(dir) => self.open_local(dir, window, cx),
            None => {
                self.workspace = None;
                self.tree.clear();
                self.expanded.clear();
            }
        }
        self.enter_project(from, window, cx);
        self.lsp_sync(window, cx);
        let label = session.label();
        self.editor_notice = format!("Disconnected from {label}.");
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(async move { session.disconnect().await }).await;
            if let Ok(Err(e)) | Err(e) = res {
                this.update(cx, |this, cx| {
                    this.editor_notice = format!("Could not close the connection to {label}: {e}");
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    /// Makes `dir` the workspace root, local or on the connected server.
    pub(crate) fn open_dir_as_root(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.remote.clone() {
            Some(session) => self.set_remote_workspace(session, dir, window, cx),
            None => self.set_workspace(dir, window, cx),
        }
    }

    /// Goes one folder up from the workspace root.
    pub(crate) fn workspace_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self
            .workspace
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
        {
            Some(parent) => self.open_dir_as_root(parent, window, cx),
            None => {
                self.editor_notice = "Already at the top.".into();
                cx.notify();
            }
        }
    }

    /// Makes the folder selected in the tree the new root.
    pub(crate) fn open_selected_as_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tree_selected.clone() {
            Some(p) if self.path_is_dir(&p) && self.workspace.as_ref() != Some(&p) => {
                self.open_dir_as_root(p, window, cx)
            }
            _ => {
                self.editor_notice = "Select a folder in the tree first.".into();
                cx.notify();
            }
        }
    }

    /// Re-reads the root and every expanded folder.
    pub(crate) fn refresh_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut dirs: Vec<PathBuf> = self.expanded.iter().cloned().collect();
        if let Some(w) = self.workspace.clone() {
            if !dirs.contains(&w) {
                dirs.push(w);
            }
        }
        for d in dirs {
            self.load_dir(d, window, cx);
        }
    }

    /// Looks for changes on disk in the folders the tree shows and updates it only when one
    /// differs. Local folders only (a remote listing costs a round trip).
    pub(crate) fn poll_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.is_some() || self.tree_polling || !window.is_window_active() {
            return;
        }
        let Some(root) = self.workspace.clone() else {
            return;
        };
        let mut dirs: Vec<PathBuf> = self.expanded.iter().cloned().collect();
        if !dirs.contains(&root) {
            dirs.push(root);
        }
        let known: Vec<(PathBuf, Vec<Entry>)> = dirs
            .into_iter()
            .filter_map(|d| self.tree.get(&d).map(|e| (d, e.clone())))
            .collect();
        if known.is_empty() {
            return;
        }
        self.tree_polling = true;
        cx.spawn_in(window, async move |this, cx| {
            let changed = bridge::run(async move {
                tokio::task::spawn_blocking(move || {
                    known
                        .into_iter()
                        .filter_map(|(dir, old)| match workspace::read_dir(&dir) {
                            Ok(now) if now != old => Some((dir, Some(now))),
                            Err(_) if !dir.exists() => Some((dir, None)),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                })
                .await
                .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            this.update(cx, |this, cx| {
                this.tree_polling = false;
                if changed.is_empty() {
                    return;
                }
                for (dir, now) in changed {
                    match now {
                        Some(entries) => {
                            this.tree.insert(dir, entries);
                        }
                        None => {
                            this.tree.remove(&dir);
                            this.expanded.remove(&dir);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether a tree path is a folder (looked up in the listing for remote paths).
    pub(crate) fn path_is_dir(&self, p: &Path) -> bool {
        if self.remote.is_none() {
            return p.is_dir();
        }
        p.parent()
            .and_then(|d| self.tree.get(d))
            .is_some_and(|es| es.iter().any(|e| e.path == p && e.is_dir))
            || self.workspace.as_deref() == Some(p)
    }

    pub(crate) fn load_dir(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let remote = self.remote.clone();
        cx.spawn_in(window, async move |this, cx| {
            let d = dir.clone();
            let res = bridge::run(async move {
                if let Some(r) = remote {
                    return r
                        .list_dir(&d.to_string_lossy())
                        .await
                        .map(|list| {
                            workspace::finish_entries(
                                list.into_iter()
                                    .map(|e| Entry {
                                        path: d.join(&e.name),
                                        name: e.name,
                                        is_dir: e.is_dir,
                                    })
                                    .collect(),
                            )
                        })
                        .map_err(|e| e.to_string());
                }
                tokio::task::spawn_blocking(move || workspace::read_dir(&d))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()))
            })
            .await
            .and_then(|r| r);
            this.update(cx, |this, cx| {
                match res {
                    Ok(entries) => {
                        this.tree.insert(dir, entries);
                        this.remote_lost = false;
                    }
                    Err(e) => {
                        this.flag_if_lost(&e);
                        this.editor_notice = format!("Could not read folder: {e}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn toggle_dir(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.expanded.remove(&dir) {
            self.expanded.insert(dir.clone());
            // Reload on every expand so the tree reflects changes on disk.
            self.load_dir(dir, window, cx);
        }
        cx.notify();
    }

    pub(crate) fn tree_entries(&self, dir: &Path) -> Option<&Vec<Entry>> {
        self.tree.get(dir)
    }

    pub(crate) fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file_at(path, None, window, cx);
    }

    /// Opens (or focuses) a file, optionally placing the cursor on a 0-based line.
    pub(crate) fn open_file_at(
        &mut self,
        path: PathBuf,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Opening for real cancels a preview that is still being read.
        self.preview_request = None;
        if let Some(i) = self.tabs.iter().position(|t| t.path == path) {
            self.tabs[i].preview = false;
            self.leave_agent_view(cx);
            self.activate_tab(i, cx);
            if let Some(line) = line {
                self.jump_to(i, line, window, cx);
            }
            self.apply_pending_highlight(cx);
            return;
        }
        self.pending_jump = line.map(|l| (path.clone(), l));
        self.editor_notice.clear();
        let remote = self.remote.clone();
        cx.spawn_in(window, async move |this, cx| {
            let p = path.clone();
            let res = bridge::run(async move { load_for_tab(remote, &p).await })
                .await
                .and_then(|r| r);
            this.update_in(cx, |this, window, cx| match res {
                Ok((file, stamp)) => {
                    this.leave_agent_view(cx);
                    this.add_tab(path, file, stamp, false, window, cx)
                }
                Err(e) => {
                    this.flag_if_lost(&e);
                    this.editor_notice = format!("{}: {e}", file_name(&path));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Middle click on a search result or a changed file: opens the file in a tab behind the
    /// current one (like a background tab in a browser), with the cursor on `line` if given.
    pub(crate) fn open_file_background(
        &mut self,
        path: PathBuf,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.agent_view.active {
            // Its tab is out of sight there.
            self.info_notice = format!("Opened {} in the editor.", file_name(&path));
        }
        if self.tabs.iter().any(|t| t.path == path) {
            self.keep_tab_at(&path, line, window, cx);
            return;
        }
        let remote = self.remote.clone();
        let p = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(async move { load_for_tab(remote, &p).await })
                .await
                .and_then(|r| r);
            this.update_in(cx, |this, window, cx| match res {
                Ok((file, stamp)) => {
                    let current = this.tabs.get(this.active).map(|t| t.path.clone());
                    // Not the pending jump of another open: that one belongs to its own tab.
                    let jump = this.pending_jump.take();
                    this.add_tab(path.clone(), file, stamp, false, window, cx);
                    this.pending_jump = jump;
                    if let Some(i) =
                        current.and_then(|c| this.tabs.iter().position(|t| t.path == c))
                    {
                        this.active = i;
                    }
                    this.keep_tab_at(&path, line, window, cx);
                }
                Err(e) => {
                    this.flag_if_lost(&e);
                    this.editor_notice = format!("{}: {e}", file_name(&path));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Called whenever an editor changes. When its find bar's text changed, jump to the
    /// nearest match right away (the find bar itself only moves on Enter). Cheap otherwise:
    /// one string comparison.
    fn find_as_you_type(&mut self, editor: &Entity<EditorState>, cx: &mut Context<Self>) {
        let (query, active) = {
            let s = editor.read(cx).search_session();
            (s.query.clone(), s.is_active())
        };
        let id = editor.entity_id();
        let Some(tab) = self.tabs.iter_mut().find(|t| t.editor.entity_id() == id) else {
            return;
        };
        if !active || query == tab.find_query {
            return;
        }
        tab.find_query = query.clone();
        if query.is_empty() {
            return;
        }
        // In an observer the editor is not being updated, so it can be updated here. Defer
        // anyway: the change that triggered this may still be in progress on the stack.
        let editor = editor.clone();
        cx.defer(move |cx| {
            editor.update(cx, |s, cx| {
                s.next_search_match(cx);
            });
        });
    }

    /// Keeps the project-search highlights in open files in step with the search box, like
    /// VS Code: a new search re-marks them, a cleared one (`None`) removes them. Only tabs
    /// showing project-search highlights are touched (search active without the find bar,
    /// which only `apply_pending_highlight` sets up); an open find bar belongs to the user.
    pub(crate) fn sync_search_highlights(&mut self, query: Option<&str>, cx: &mut Context<Self>) {
        let query = query.filter(|q| !q.is_empty());
        let opts = self.search_opts;
        for t in &mut self.tabs {
            let s = t.editor.read(cx).search_session();
            if !s.is_active() || s.open {
                continue;
            }
            let editor = t.editor.clone();
            match query {
                Some(q) => {
                    // No find-as-you-type jump: the user is in the search panel, not here.
                    t.find_query = q.to_string();
                    let q = q.to_string();
                    editor.update(cx, |s, cx| {
                        s.set_search_query(q, !opts.case, cx);
                        s.set_search_whole_word(opts.word, cx);
                    });
                }
                None => editor.update(cx, |s, cx| s.close_search(cx)),
            }
        }
    }

    /// Highlights the search text in a file opened from the search results, once its tab
    /// exists: every match is marked, without opening the find bar, so typing still goes to
    /// the code. The marks stay until the search box changes or is cleared (or the find bar
    /// is opened and closed). Follows the switches of the project search.
    fn apply_pending_highlight(&mut self, cx: &mut Context<Self>) {
        let Some((path, query)) = self.pending_highlight.clone() else {
            return;
        };
        let Some(t) = self.tabs.iter_mut().find(|t| t.path == path) else {
            return;
        };
        if query.is_empty() {
            self.pending_highlight = None;
            return;
        }
        // The cursor is already on the hit's line: no find-as-you-type jump for this query.
        t.find_query = query.clone();
        let editor = t.editor.clone();
        self.pending_highlight = None;
        let opts = self.search_opts;
        editor.update(cx, |s, cx| {
            s.set_search_query(query, !opts.case, cx);
            s.set_search_whole_word(opts.word, cx);
        });
    }

    /// Keeps an open tab (no longer a preview) and puts its cursor on `line` if given, without
    /// switching to it or taking focus.
    fn keep_tab_at(
        &mut self,
        path: &Path,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.path == path) {
            t.preview = false;
            let editor = t.editor.clone();
            if let Some(line) = line {
                editor.update(cx, |s, cx| {
                    s.set_cursor_position(Position::new(line as u32, 0), window, cx)
                });
            }
            cx.notify();
        }
        self.apply_pending_highlight(cx);
    }

    /// Single click in the tree: shows the file in the preview tab, replacing the previous
    /// preview. If clicks come faster than files are read, only the last one gets an editor.
    pub(crate) fn open_preview(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = self.tabs.iter().position(|t| t.path == path) {
            self.preview_request = None;
            self.leave_agent_view(cx);
            self.activate_tab(i, cx);
            return;
        }
        self.preview_request = Some(path.clone());
        self.editor_notice.clear();
        // The first click of a burst opens at once; clicks right after another one wait a
        // moment, so clicking through a list builds an editor only for where you stop.
        let rapid = self
            .last_preview_at
            .is_some_and(|t| t.elapsed() < RAPID_CLICK_WINDOW);
        self.last_preview_at = Some(std::time::Instant::now());
        let remote = self.remote.clone();
        cx.spawn_in(window, async move |this, cx| {
            let p = path.clone();
            let res = bridge::run(async move { load_for_tab(remote, &p).await })
                .await
                .and_then(|r| r);
            if rapid {
                cx.background_executor().timer(RAPID_CLICK_DELAY).await;
            }
            this.update_in(cx, |this, window, cx| {
                // A newer click (or a real open) has taken over: do not build this editor.
                if this.preview_request.as_ref() != Some(&path) {
                    return;
                }
                this.preview_request = None;
                match res {
                    Ok((file, stamp)) => {
                        this.leave_agent_view(cx);
                        this.add_tab(path, file, stamp, true, window, cx)
                    }
                    Err(e) => {
                        this.flag_if_lost(&e);
                        this.editor_notice = format!("{}: {e}", file_name(&path));
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn add_tab(
        &mut self,
        path: PathBuf,
        file: Opened,
        stamp: Option<remote::FileStamp>,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.path == path) {
            // Already open: opening for real keeps it for good.
            if !preview {
                t.preview = false;
                cx.notify();
            }
            return;
        }
        let _t = crate::perf::timer("add_tab", 1);
        // An image tab gets an empty editor too, so code that walks the tabs needs no
        // special case; it is never shown, edited or saved.
        let (text, encoding, style, image) = match file {
            Opened::Text(text, enc, style) => (text, enc, style, None),
            Opened::Image(f) => (String::new(), Encoding::Utf8, FileStyle::default(), Some(f)),
        };
        let lang = if image.is_some() {
            "text"
        } else {
            workspace::language_name(&path)
        };
        let editor = cx.new(|cx| EditorState::new(window, cx).language(lang).searchable(true));
        // Configure the empty editor first: changing wrapping or folding after the text is in
        // makes the editor lay the whole document out again.
        let lines = text.bytes().filter(|b| *b == b'\n').count() + 1;
        let config = self.editor_config(lines, &style);
        let _p = crate::perf::timer("  configure_editor", 1);
        self.configure_editor(&editor, None, &config, window, cx);
        drop(_p);
        if self.settings.bool("soft_wrap") && !config.wrap && image.is_none() {
            self.info_notice = format!(
                "“{}” has {lines} lines, so word wrap is off for it to keep it fast.",
                file_name(&path)
            );
        }
        let _p = crate::perf::timer("  set_value", 1);
        editor.update(cx, |s, cx| s.set_value(text, window, cx));
        drop(_p);
        if image.is_none() {
            let _p = crate::perf::timer("  install_completions", 1);
            self.install_completions(&editor, &path, cx);
        }
        let marks = super::gutter::SharedMarks::default();
        editor.update(cx, |s, cx| {
            s.create_line_decorations_collection(
                std::rc::Rc::new(super::gutter::GitMarks(marks.clone())),
                cx,
            );
        });
        let id = editor.entity_id();
        // `set_value` emits no Change, so only real edits mark the tab dirty.
        let sub =
            cx.subscribe_in(
                &editor,
                window,
                move |this, _, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Change) {
                        this.lsp_edited(id, window, cx);
                        // A Markdown preview follows the text as it is typed.
                        if matches!(this.side_pane, Some(super::SidePane::Preview(_))) {
                            cx.notify();
                        }
                        let mut pending: Option<(PathBuf, u64)> = None;
                        if let Some(t) = this.tabs.iter_mut().find(|t| t.editor.entity_id() == id) {
                            t.edit_gen += 1;
                            pending = Some((t.path.clone(), t.edit_gen));
                            // Editing a preview keeps it.
                            t.preview = false;
                            if !t.dirty {
                                t.dirty = true;
                                cx.notify();
                            }
                        }
                        // "Instant" waits a beat so it does not save on every keystroke (longer over ssh).
                        let delay =
                            match this.settings.text("auto_save").as_str() {
                                "instant" => Some(std::time::Duration::from_millis(
                                    if this.remote.is_some() { 1500 } else { 400 },
                                )),
                                "delay" => Some(std::time::Duration::from_secs(
                                    this.settings.int("auto_save_seconds") as u64,
                                )),
                                _ => None,
                            };
                        if let (Some((path, gen)), Some(delay)) = (pending, delay) {
                            this.schedule_auto_save(path, gen, delay, window, cx);
                        }
                    }
                },
            );
        let editor_for_find = editor.clone();
        let new_tab = Tab {
            path,
            editor,
            dirty: false,
            preview,
            edit_gen: 0,
            saving: false,
            save_after: false,
            stamp,
            disk: None,
            disk_seen: false,
            lines,
            applied: config,
            marks,
            gutter_key: None,
            find_query: String::new(),
            encoding,
            style,
            image,
            _sub: sub,
            _find: cx.observe(&editor_for_find, |this, editor, cx| {
                this.find_as_you_type(&editor, cx)
            }),
        };
        // A preview takes the place of the previous preview, if there is one.
        match self
            .tabs
            .iter()
            .position(|t| preview && t.preview && !t.dirty)
        {
            Some(i) => {
                self.tabs[i] = new_tab;
                self.active = i;
            }
            None => {
                self.tabs.push(new_tab);
                self.active = self.tabs.len() - 1;
            }
        }
        self.refresh_gutter(window, cx);
        if let Some((p, line)) = self.pending_jump.take() {
            if self.tabs[self.active].path == p {
                self.jump_to(self.active, line, window, cx);
            }
        }
        self.apply_pending_highlight(cx);
        self.lsp_sync(window, cx);
        cx.notify();
    }

    fn jump_to(&mut self, tab: usize, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.tabs.get(tab).filter(|t| t.image.is_none()) {
            let editor = t.editor.clone();
            editor.update(cx, |s, cx| {
                s.set_cursor_position(Position::new(line as u32, 0), window, cx)
            });
            if !self.agent_view.active {
                editor.update(cx, |s, cx| s.focus(window, cx));
            }
        }
    }

    pub(crate) fn activate_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.tabs.len() {
            self.active = i;
            self.pending_close = None;
            cx.notify();
        }
    }

    pub(crate) fn close_tab(&mut self, i: usize, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(i) else { return };
        if tab.dirty && self.pending_close.as_ref() != Some(&tab.path) {
            self.pending_close = Some(tab.path.clone());
            self.editor_notice = format!(
                "“{}” has unsaved changes. Save with Ctrl+S, or close again to discard.",
                file_name(&tab.path)
            );
            cx.notify();
            return;
        }
        self.pending_close = None;
        self.editor_notice.clear();
        self.remember_closed(i, cx);
        self.forget_tab(i, cx);
    }

    /// Removes a tab without asking and without offering it for reopening (its file is
    /// gone, or it was already remembered).
    pub(crate) fn forget_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        let (p, id) = (self.tabs[i].path.clone(), self.tabs[i].editor.entity_id());
        self.lsp_closed(&p, id);
        self.tabs.remove(i);
        self.active = active_after_removing(self.active, &[i], self.tabs.len());
        cx.notify();
    }

    /// Notes a tab the user closes, for Ctrl+Shift+T.
    fn remember_closed(&mut self, i: usize, cx: &App) {
        let Some(t) = self.tabs.get(i) else { return };
        let line = t.editor.read(cx).cursor_position().line as usize;
        let path = t.path.clone();
        self.closed_tabs.retain(|(p, _)| p != &path);
        self.closed_tabs.push((path, line));
        let extra = self.closed_tabs.len().saturating_sub(CLOSED_TABS_MAX);
        self.closed_tabs.drain(..extra);
    }

    /// Ctrl+Shift+T: opens the most recently closed tab again, at the line it was on.
    pub(crate) fn reopen_closed_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some((path, line)) = self.closed_tabs.pop() {
            // Opened again some other way since: try the one closed before it.
            if self.tabs.iter().any(|t| t.path == path) {
                continue;
            }
            self.open_file_at(path, Some(line), window, cx);
            return;
        }
        self.info_notice = "There are no closed tabs to reopen.".into();
        cx.notify();
    }

    /// Closes several tabs at once (tab menu). Tabs with unsaved edits are kept open.
    pub(crate) fn close_tabs(&mut self, which: CloseWhich, cx: &mut Context<Self>) {
        let dirty: Vec<bool> = self.tabs.iter().map(|t| t.dirty).collect();
        let (close, dirty) = tabs_to_close(which, &dirty);
        // The tab the menu was opened on becomes the active one, as in VS Code.
        let focus = match which {
            CloseWhich::Others(k) | CloseWhich::Right(k) => self.tabs.get(k),
            _ => self.tabs.get(self.active),
        }
        .map(|t| t.path.clone());
        for &i in &close {
            self.remember_closed(i, cx);
        }
        for &i in close.iter().rev() {
            self.forget_tab(i, cx);
        }
        if let Some(i) = focus.and_then(|p| self.tabs.iter().position(|t| t.path == p)) {
            self.active = i;
        }
        self.pending_close = None;
        if !dirty.is_empty() && !matches!(which, CloseWhich::Saved) {
            self.info_notice = match dirty.len() {
                1 => "Kept 1 tab open because it has unsaved changes.".into(),
                n => format!("Kept {n} tabs open because they have unsaved changes."),
            };
        }
        cx.notify();
    }

    /// Saves this tab as UTF-8 from now on (status bar, for files stored in another
    /// encoding). Takes effect at the next save.
    pub(crate) fn convert_to_utf8(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.get_mut(i) else {
            return;
        };
        if t.encoding == Encoding::Utf8 || t.image.is_some() {
            return;
        }
        let was = t.encoding.label();
        t.encoding = Encoding::Utf8;
        t.dirty = true;
        self.info_notice = format!(
            "“{}” will be saved as UTF-8 instead of {was}. Save to write it.",
            file_name(&t.path)
        );
        cx.notify();
    }

    /// Puts a file read again from disk into its (clean) tab.
    pub(crate) fn reload_tab(
        &mut self,
        i: usize,
        file: Opened,
        stamp: Option<remote::FileStamp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.tabs.get_mut(i) else {
            return;
        };
        match file {
            Opened::Image(f) => t.image = Some(f),
            Opened::Text(text, enc, style) => {
                t.encoding = enc;
                t.style = style;
                let ed = t.editor.clone();
                if ed.read(cx).value().as_ref() != text.as_str() {
                    ed.update(cx, |s, cx| s.set_value(text, window, cx));
                }
            }
        }
        let t = &mut self.tabs[i];
        t.dirty = false;
        if stamp.is_some() {
            t.stamp = stamp;
        }
        self.reconfigure_tab(i, window, cx);
        cx.notify();
    }

    /// Saves the tab with the keyboard focus (either side of a split), else the active one.
    pub(crate) fn save_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let i = self.focused_tab(window, cx).unwrap_or(self.active);
        if self.settings.bool("format_on_save") && self.tabs.get(i).is_some_and(|t| !t.saving) {
            self.format_tab(i, true, window, cx);
        } else {
            self.save_tab(i, false, window, cx);
        }
    }

    /// Applies the editor settings to one editor (also used when they change).
    /// The editor options the settings ask for, adjusted for a file of `lines` lines: word
    /// wrap lays out the whole document at once and takes seconds on a big file, and folding,
    /// indent guides and whitespace marks are also work that grows with the file.
    pub(crate) fn editor_config(&self, lines: usize, style: &FileStyle) -> EditorConfig {
        let s = &self.settings;
        let style = self.style_in_use(style);
        let (wrap_ok, extras_ok) = size_limits(lines);
        let huge = !extras_ok;
        EditorConfig {
            tab_size: style.width.unwrap_or(s.int("tab_size") as usize),
            hard_tabs: style.tabs.unwrap_or(!s.bool("insert_spaces")),
            wrap: s.bool("soft_wrap") && wrap_ok,
            numbers: s.bool("line_numbers"),
            guides: s.bool("indent_guides") && !huge,
            whitespace: s.bool("show_whitespace") && !huge,
            folding: s.bool("code_folding") && !huge,
            close: s.bool("auto_close_brackets"),
            smart: s.bool("smart_indent"),
        }
    }

    /// A file's own style, or nothing when the user switched following it off.
    fn style_in_use(&self, style: &FileStyle) -> FileStyle {
        if self.settings.bool("file_indent") {
            *style
        } else {
            FileStyle::default()
        }
    }

    /// Sets how the active tab is indented (status bar), until it is closed.
    pub(crate) fn set_indent(
        &mut self,
        tabs: bool,
        width: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let i = self.active;
        let Some(t) = self.tabs.get_mut(i) else {
            return;
        };
        t.style.tabs = Some(tabs);
        t.style.width = Some(width);
        self.reconfigure_tab(i, window, cx);
        cx.notify();
    }

    /// Applies editor options, calling only the setters whose value differs from `prev`
    /// (`None` = everything). Changing wrapping or folding makes the editor lay the whole
    /// document out again, which takes seconds on a big file, so unchanged options are
    /// never touched.
    pub(crate) fn configure_editor(
        &self,
        editor: &Entity<EditorState>,
        prev: Option<&EditorConfig>,
        c: &EditorConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = |f: fn(&EditorConfig) -> bool| prev.is_none_or(|p| f(p) != f(c));
        let tab = TabSize {
            tab_size: c.tab_size,
            hard_tabs: c.hard_tabs,
        };
        let tab_changed =
            prev.is_none_or(|p| (p.tab_size, p.hard_tabs) != (c.tab_size, c.hard_tabs));
        let (wrap, numbers, guides) = (
            changed(|c| c.wrap),
            changed(|c| c.numbers),
            changed(|c| c.guides),
        );
        let (whitespace, folding, close, smart) = (
            changed(|c| c.whitespace),
            changed(|c| c.folding),
            changed(|c| c.close),
            changed(|c| c.smart),
        );
        editor.update(cx, |e, cx| {
            if wrap {
                e.set_soft_wrap(c.wrap, window, cx);
            }
            if numbers {
                e.set_line_number(c.numbers, window, cx);
            }
            if tab_changed {
                e.set_tab_size(tab, cx);
            }
            if guides {
                e.set_indent_guides(c.guides, window, cx);
            }
            if whitespace {
                e.set_show_whitespaces(c.whitespace, window, cx);
            }
            if folding {
                e.set_folding(c.folding, window, cx);
            }
            if close {
                e.set_auto_close(c.close, window, cx);
            }
            if smart {
                e.set_smart_indent(c.smart, window, cx);
            }
        });
    }

    /// Re-applies the editor options of every open tab after a settings change.
    pub(crate) fn reconfigure_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for i in 0..self.tabs.len() {
            self.reconfigure_tab(i, window, cx);
        }
    }

    fn reconfigure_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = self.editor_config(self.tabs[i].lines, &self.tabs[i].style);
        if cfg != self.tabs[i].applied {
            let (editor, prev) = (self.tabs[i].editor.clone(), self.tabs[i].applied.clone());
            self.configure_editor(&editor, Some(&prev), &cfg, window, cx);
            self.tabs[i].applied = cfg;
        }
    }

    /// Saves the tab `delay` after its last edit, if it has not changed since (`gen`).
    /// If an earlier save is still running it tries again shortly.
    fn schedule_auto_save(
        &mut self,
        path: PathBuf,
        gen: u64,
        delay: std::time::Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update_in(cx, |this, window, cx| {
                let Some(i) = this
                    .tabs
                    .iter()
                    .position(|t| t.path == path && t.edit_gen == gen && t.dirty)
                else {
                    return;
                };
                if this.tabs[i].saving {
                    this.schedule_auto_save(
                        path.clone(),
                        gen,
                        std::time::Duration::from_millis(300),
                        window,
                        cx,
                    );
                } else {
                    this.save_tab(i, true, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Saves one tab. `auto` marks an automatic save: it writes the text as typed (no
    /// whitespace cleanup under your cursor) and never overwrites a file that changed on the
    /// server; only an explicit save can do that.
    pub(crate) fn save_tab(
        &mut self,
        index: usize,
        auto: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(index).filter(|t| t.image.is_none()) else {
            return;
        };
        if tab.saving {
            // An explicit save must not be lost behind an automatic one (it may trim
            // whitespace, or overwrite after a conflict): run it when that one is done.
            if !auto {
                self.tabs[index].save_after = true;
            }
            return;
        }
        let (path, editor, saved_gen) = (tab.path.clone(), tab.editor.clone(), tab.edit_gen);
        let encoding = tab.encoding;
        let style = self.style_in_use(&tab.style);
        let original = editor.read(cx).value().to_string();
        let text = if auto {
            original.clone()
        } else {
            let trim = style
                .trim
                .unwrap_or(self.settings.bool("trim_trailing_whitespace"));
            match style.final_newline {
                // `.editorconfig` only asks for a newline at the end, not for a single one.
                Some(add) => {
                    let mut text = workspace::prepare_for_save(&original, trim, false);
                    if add && !text.is_empty() && !text.ends_with('\n') {
                        text.push_str(if text.contains("\r\n") { "\r\n" } else { "\n" });
                    }
                    text
                }
                None => workspace::prepare_for_save(
                    &original,
                    trim,
                    self.settings.bool("final_newline"),
                ),
            }
        };
        let bytes = match crate::encoding::encode(&text, encoding) {
            Ok(b) => b,
            Err(c) => {
                self.editor_notice = format!(
                    "Could not save “{}”: {} can't store the character “{c}”. Click “{}” in the status bar to save the file as UTF-8 instead.",
                    file_name(&path),
                    encoding.label(),
                    encoding.label()
                );
                cx.notify();
                return;
            }
        };
        self.tabs[index].saving = true;
        if text != original {
            // Show what is saved, keeping the cursor where it was.
            let shown = text.clone();
            editor.update(cx, |e, cx| {
                let pos = e.cursor_position();
                e.set_value(shown, window, cx);
                e.set_cursor_position(pos, window, cx);
            });
        }
        let remote = self.remote.clone();
        // After a conflict the user saves again to overwrite: drop the stamp check.
        let stamp = if !auto && self.overwrite_ok.as_ref() == Some(&path) {
            None
        } else {
            self.tabs.get(index).and_then(|t| t.stamp.clone())
        };
        cx.spawn_in(window, async move |this, cx| {
            let p = path.clone();
            let res = bridge::run(async move {
                match remote {
                    Some(r) => r
                        .write_file(&p.to_string_lossy(), &bytes, stamp.as_ref())
                        .await
                        .map(Some)
                        .map_err(|e| (e == remote::RemoteError::Conflict, e.to_string())),
                    None => workspace::save_bytes(&p, &bytes)
                        .await
                        .map(|_| None)
                        .map_err(|e| (false, e.to_string())),
                }
            })
            .await
            .map_err(|e| (false, e))
            .and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                let mut again = None;
                if let Some(i) = this.tabs.iter().position(|t| t.path == path) {
                    let t = &mut this.tabs[i];
                    t.saving = false;
                    if std::mem::take(&mut t.save_after) {
                        again = Some(i);
                    }
                }
                match res {
                    Ok(new_stamp) => {
                        if let Some(t) = this.tabs.iter_mut().find(|t| t.path == path) {
                            // Edits typed while the save ran are not saved yet: stay dirty.
                            if t.edit_gen == saved_gen {
                                t.dirty = false;
                            }
                            if new_stamp.is_some() {
                                t.stamp = new_stamp;
                            }
                        }
                        this.overwrite_ok = None;
                        this.editor_notice.clear();
                        this.quit_armed = false;
                        this.lsp_saved(&path);
                    }
                    Err((true, _)) => {
                        // Only an explicit save may overwrite: arm it for the next Ctrl+S.
                        this.overwrite_ok = Some(path.clone());
                        this.editor_notice = format!(
                            "“{}” changed on the server since you opened it. Press Ctrl+S to overwrite it.",
                            file_name(&path)
                        );
                    }
                    Err((false, e)) => {
                        this.flag_if_lost(&e);
                        this.editor_notice = format!("Could not save {}: {e}", file_name(&path))
                    }
                }
                if let Some(i) = again {
                    this.save_tab(i, false, window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// After the agent (or a revert) changed `path` on disk: reload its tab if it is
    /// clean, warn if it has unsaved edits, and refresh the folder listing.
    pub(crate) fn refresh_after_disk_change(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.tabs.iter().find(|t| t.path == path) {
            if tab.dirty {
                self.editor_notice = format!(
                    "The agent changed “{}”, which has unsaved edits here. Saving will overwrite its change.",
                    file_name(path)
                );
            } else {
                let p = path.to_path_buf();
                let remote = self.remote.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let q = p.clone();
                    let res = bridge::run(async move { load_for_tab(remote, &q).await })
                        .await
                        .and_then(|r| r);
                    this.update_in(cx, |this, window, cx| {
                        let Some(i) = this.tabs.iter().position(|t| t.path == p) else {
                            return;
                        };
                        match res {
                            Ok((file, stamp)) => this.reload_tab(i, file, stamp, window, cx),
                            Err(_) => {
                                // The file no longer exists (e.g. a created file was reverted).
                                this.forget_tab(i, cx);
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
        if let Some(dir) = path.parent().filter(|d| self.expanded.contains(*d)) {
            self.load_dir(dir.to_path_buf(), window, cx);
        }
        cx.notify();
    }
}

impl Workbench {
    pub(crate) fn toggle_edits(&mut self, cx: &mut Context<Self>) {
        self.allow_edits = !self.allow_edits;
        let v = if self.allow_edits { "on" } else { "off" };
        self.settings.set(&self.db, "allow_edits", v);
        cx.notify();
    }

    pub(crate) fn show_sidebar(&mut self, mode: SidebarMode, cx: &mut Context<Self>) {
        self.sidebar = mode;
        self.screen = Screen::Workbench;
        if self.reveal_agent_sidebar(cx) {
            cx.notify();
            return;
        }
        self.sidebar_wanted = true;
        self.sidebar_closed = false;
        cx.notify();
    }

    /// Called when the window is asked to close. With unsaved edits the first
    /// request is refused with a warning; asking again discards them.
    pub(crate) fn should_close(&mut self, cx: &mut Context<Self>) -> bool {
        let dirty: Vec<String> = self
            .tabs
            .iter()
            .filter(|t| t.dirty)
            .map(|t| file_name(&t.path))
            .collect();
        if dirty.is_empty() || self.quit_armed {
            self.save_running(cx);
            self.save_agent_view(true, cx);
            self.drop_copies();
            self.mount = None; // unmount any sshfs mount before the window closes
            if let Some(r) = &self.remote {
                r.disconnect_blocking();
            }
            return true;
        }
        self.quit_armed = true;
        self.editor_notice = format!(
            "Unsaved changes in {}. Save with Ctrl+S, or close the window again to discard them.",
            dirty.join(", ")
        );
        cx.notify();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn big_files_lose_the_features_that_scale_with_size() {
        assert_eq!(size_limits(1), (true, true));
        assert_eq!(size_limits(WRAP_MAX_LINES), (true, true));
        assert_eq!(size_limits(WRAP_MAX_LINES + 1), (false, true));
        assert_eq!(size_limits(HUGE_FILE_LINES), (false, true));
        assert_eq!(size_limits(HUGE_FILE_LINES + 1), (false, false));
    }

    #[core::prelude::v1::test]
    fn closing_several_tabs_spares_unsaved_ones() {
        // Tabs 1 and 3 have unsaved edits.
        let dirty = [false, true, false, true, false];
        assert_eq!(
            tabs_to_close(CloseWhich::Others(2), &dirty),
            (vec![0, 4], vec![1, 3])
        );
        assert_eq!(
            tabs_to_close(CloseWhich::Right(1), &dirty),
            (vec![2, 4], vec![3])
        );
        assert_eq!(
            tabs_to_close(CloseWhich::Saved, &dirty),
            (vec![0, 2, 4], vec![1, 3])
        );
        assert_eq!(
            tabs_to_close(CloseWhich::All, &dirty),
            (vec![0, 2, 4], vec![1, 3])
        );
        assert_eq!(
            tabs_to_close(CloseWhich::Right(4), &dirty),
            (vec![], vec![])
        );
    }

    #[core::prelude::v1::test]
    fn closing_tabs_keeps_the_active_one() {
        // [A,B,C,D] with C active; closing A leaves [B,C,D] and C is now index 1.
        assert_eq!(active_after_removing(2, &[0], 3), 1);
        // Closing a tab after the active one changes nothing.
        assert_eq!(active_after_removing(1, &[3], 3), 1);
        // Closing the active tab: the next one takes its place, or the last one.
        assert_eq!(active_after_removing(1, &[1], 3), 1);
        assert_eq!(active_after_removing(3, &[3], 3), 2);
        // Several at once (a deleted folder), on both sides.
        assert_eq!(active_after_removing(3, &[0, 1, 4], 2), 1);
        assert_eq!(active_after_removing(0, &[0], 0), 0);
    }
}
