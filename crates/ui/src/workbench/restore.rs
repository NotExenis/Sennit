//! Saving what is open (tabs, cursor lines, expanded folders, side bar, chat, terminal,
//! window size) and bringing it back at the next start. The format lives in
//! `crate::session`.

use super::files::load_for_tab;
use super::{SidebarMode, Workbench};
use crate::bridge;
use crate::session::{project_setting, SavedTab, SavedWindow, Session, Unsent, MAX_TABS, SETTING};
use gpui_kit::component::input::Position;
use gpui_kit::*;
use std::path::PathBuf;

/// The window size the last session ended with, for `main` to open the window with.
pub(crate) fn saved_window_bounds(cx: &App) -> Option<WindowBounds> {
    let db = store::Db::open(&super::data_root().join("app.db")).ok()?;
    let w = Session::from_json(&db.get_setting(SETTING).ok().flatten()?).window?;
    let bounds = Bounds::centered(None, size(px(w.width), px(w.height)), cx);
    Some(if w.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    })
}

pub(super) fn sidebar_name(mode: SidebarMode) -> &'static str {
    match mode {
        SidebarMode::Files => "files",
        SidebarMode::Search => "search",
        SidebarMode::Git => "git",
        SidebarMode::Chats => "chats",
    }
}

/// What `sidebar_name` named; the chats for anything else.
pub(super) fn sidebar_mode(name: &str) -> SidebarMode {
    match name {
        "files" => SidebarMode::Files,
        "search" => SidebarMode::Search,
        "git" => SidebarMode::Git,
        _ => SidebarMode::Chats,
    }
}

impl Workbench {
    /// What was written in the open chats but not sent.
    fn unsent(&self, cx: &App) -> Vec<Unsent> {
        let of = |id: Option<i64>| -> Unsent {
            let (text, files) = if id == self.current {
                let text = self.chat_input.read(cx).value().to_string();
                (text, self.attachments.clone())
            } else {
                let parked = self.parked.get(&id);
                parked.map_or_else(Default::default, |p| (p.text.clone(), p.files.clone()))
            };
            let queued = self.queued.iter().filter(|q| Some(q.chat_id) == id);
            let queued = queued.map(|q| (q.text.clone(), q.files.clone())).collect();
            (id, text, files, queued)
        };
        let all = self.open_chats.iter().map(|t| of(t.id));
        all.filter(|u| !(u.1.trim().is_empty() && u.2.is_empty() && u.3.is_empty()))
            .collect()
    }

    /// What is open right now.
    fn capture_session(&self, window: &Window, cx: &App) -> Session {
        // Remote folders reconnect through `last_remote`; their tabs are not reopened.
        let local = self.workspace.as_ref().filter(|_| self.remote.is_none());
        let tabs = if local.is_some() {
            self.tabs
                .iter()
                .take(MAX_TABS)
                .map(|t| {
                    let pos = t.editor.read(cx).cursor_position();
                    SavedTab {
                        path: t.path.to_string_lossy().into_owned(),
                        line: pos.line,
                        col: pos.character,
                        preview: t.preview,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut expanded: Vec<String> = match local {
            Some(root) => self
                .expanded
                .iter()
                .filter(|p| p.starts_with(root) && *p != root)
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            None => Vec::new(),
        };
        expanded.sort();
        let window = match window.window_bounds() {
            WindowBounds::Windowed(b) => (b, false),
            WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => (b, true),
        };
        Session {
            workspace: local.map(|p| p.to_string_lossy().into_owned()),
            tabs,
            active: self.active,
            expanded,
            sidebar: sidebar_name(if self.agent_view.active {
                self.editor_sidebar
            } else {
                self.sidebar
            })
            .into(),
            chat: self.current,
            chats: self.open_chats.iter().filter_map(|t| t.id).collect(),
            unsent: self.unsent(cx),
            chat_open: self.chat_visible(),
            terminal_open: self.terminal.is_some()
                && if self.agent_view.active {
                    self.editor_terminal
                } else {
                    self.show_terminal
                },
            window: Some(SavedWindow {
                width: f32::from(window.0.size.width),
                height: f32::from(window.0.size.height),
                maximized: window.1,
            }),
        }
    }

    /// Stores what is open, if it changed since the last save. Cheap enough for the 2 s tick.
    pub(crate) fn save_session(&mut self, window: &Window, cx: &App) {
        self.save_agent_view(false, cx);
        if self.restoring {
            return;
        }
        let own = project_setting(self.project().as_deref());
        let json = self.capture_session(window, cx).to_json();
        if (&own, &json) != (&self.session_saved.0, &self.session_saved.1) {
            let _ = self.db.set_setting(SETTING, &json);
            let _ = self.db.set_setting(&own, &json);
            self.session_saved = (own, json);
        }
    }

    /// Brings back the open folder's tabs and expanded folders. Files are read off the UI
    /// thread; missing ones are skipped.
    pub(crate) fn restore_files(
        &mut self,
        s: &Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(root) = self.workspace.clone().filter(|_| self.remote.is_none()) {
            for dir in &s.expanded {
                let dir = PathBuf::from(dir);
                if dir.starts_with(&root) && dir.is_dir() && self.expanded.insert(dir.clone()) {
                    self.load_dir(dir, window, cx);
                }
            }
            let (tabs, active) = s.tabs_for(&root.to_string_lossy());
            if !tabs.is_empty() {
                self.reopen_tabs(tabs.to_vec(), active, window, cx);
            }
        }
    }

    /// At startup: brings back the previous session on top of the reopened folder.
    pub(crate) fn restore_session(
        &mut self,
        s: Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restore_files(&s, window, cx);
        match s.sidebar.as_str() {
            "search" => self.sidebar = SidebarMode::Search,
            "chats" => self.sidebar = SidebarMode::Chats,
            "git" if self.workspace.is_some() => self.show_source_control(window, cx),
            _ => {}
        }
        if let Some((_, text, ..)) = s.unsent.iter().find(|u| u.0.is_none()) {
            let text = text.clone();
            if self.current.is_none() {
                self.chat_input
                    .update(cx, |i, cx| i.set_value(text, window, cx));
            } else {
                self.parked.entry(None).or_default().text = text;
            }
        }
        self.show_project_chats(&s, window, cx);
        if s.chat_open {
            self.show_chat_pane();
        } else {
            self.welcome_chat = false;
            if !s.tabs.is_empty() {
                self.show_chat = false;
            }
        }
        if s.terminal_open && !self.show_terminal {
            self.toggle_terminal(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn reopen_tabs(
        &mut self,
        tabs: Vec<SavedTab>,
        active: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restoring = true;
        let project = self.project();
        let active_path = PathBuf::from(&tabs[active].path);
        cx.spawn_in(window, async move |this, cx| {
            let paths: Vec<PathBuf> = tabs.iter().map(|t| PathBuf::from(&t.path)).collect();
            let read = bridge::run(async move {
                let mut out = Vec::with_capacity(paths.len());
                for p in paths {
                    out.push(load_for_tab(None, &p).await.ok());
                }
                out
            })
            .await
            .unwrap_or_default();
            this.update_in(cx, |this, window, cx| {
                // Another folder was opened meanwhile.
                if this.project() != project {
                    return;
                }
                for (t, file) in tabs.iter().zip(read) {
                    let Some((file, stamp)) = file else { continue };
                    let path = PathBuf::from(&t.path);
                    this.add_tab(path.clone(), file, stamp, t.preview, window, cx);
                    if let Some(tab) = this.tabs.iter().find(|x| x.path == path) {
                        tab.editor.update(cx, |e, cx| {
                            e.set_cursor_position(Position::new(t.line, t.col), window, cx)
                        });
                    }
                }
                if let Some(i) = this.tabs.iter().position(|x| x.path == active_path) {
                    this.active = i;
                    if this.tabs[i].image.is_none() && !this.agent_view.active {
                        let editor = this.tabs[i].editor.clone();
                        editor.update(cx, |e, cx| e.focus(window, cx));
                    }
                }
                this.restoring = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
