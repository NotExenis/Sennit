//! Projects: what belongs to the open folder (its tabs, its chats), what happens to them when
//! another folder is opened, and the menus and windows to get there.

use super::files::file_name;
use super::{
    chat_tabs, CloseFolder, CloseTab, NewFile, NewUntitledFile, NewWindow, OpenFile, OpenFolder,
    OpenFolderInNewWindow, Queued, Save, SaveAs, Screen, ShowSettings, Workbench,
};
use crate::session::{self, Session};
use crate::untitled::is_untitled;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::*;
use gpui_kit::*;
use std::path::{Path, PathBuf};

/// How many recent folders the menus list.
const RECENT_SHOWN: usize = 8;

/// The name a project's chats and session are kept under: the path of a local folder,
/// `ssh:<host>:<path>` for one on a server.
pub(crate) fn key(folder: &Path, host: Option<&str>) -> String {
    match host {
        Some(h) => format!("ssh:{h}:{}", remote::posix_path(folder)),
        None => folder.to_string_lossy().into_owned(),
    }
}

/// The last part of a project's name, for display.
pub(crate) fn label(key: &str) -> String {
    crate::recent::split_label(key).0
}

/// Whether a chat of project `chat` is listed while `open` is. Without a folder open all are.
pub(crate) fn listed(chat: Option<&str>, open: Option<&str>) -> bool {
    open.is_none() || chat == open
}

/// Whether a tab stays when folder `to` replaces another one: unsaved edits are never dropped,
/// and files inside the new folder are of use there too.
fn tab_stays(path: &Path, dirty: bool, to: Option<&Path>) -> bool {
    dirty || to.is_some_and(|t| path.starts_with(t))
}

impl Workbench {
    /// The open project, if a folder is open.
    pub(crate) fn project(&self) -> Option<String> {
        let host = self.remote.as_ref().map(|r| r.label());
        Some(key(self.workspace.as_deref()?, host.as_deref()))
    }

    /// The local folder chat `id` works in when that is not the open one: a chat of another
    /// project goes on in its own folder.
    pub(crate) fn other_folder_of(&self, id: i64) -> Option<PathBuf> {
        let folder = PathBuf::from(self.db.chat_folder(id).ok().flatten()?);
        let open = self.remote.is_none() && self.workspace.as_ref() == Some(&folder);
        (!open && folder.is_absolute() && folder.is_dir()).then_some(folder)
    }

    /// Where the agent of the chat on screen works.
    pub(crate) fn shown_chat_dir(&self) -> PathBuf {
        self.chat_home.clone().unwrap_or_else(|| self.agent_cwd())
    }

    pub(crate) fn update_chat_home(&mut self) {
        self.chat_home = self.current.and_then(|id| self.other_folder_of(id));
    }

    /// A chat without a project joins the open one when it is used there.
    pub(crate) fn chat_joins_project(&self, id: i64) {
        if let Some(project) = self.project() {
            if self.db.chat_folder(id).is_ok_and(|f| f.is_none()) {
                let _ = self.db.set_chat_folder(id, &project);
            }
        }
    }

    /// What was open in `project` last time.
    pub(crate) fn load_session(&self, project: Option<&str>) -> Session {
        let read = |k: &str| self.db.get_setting(k).ok().flatten();
        if let Some(text) = read(&session::project_setting(project)) {
            return Session::from_json(&text);
        }
        // From before sessions were kept per project: one for the folder open last, with
        // chats from anywhere.
        let s = Session::from_json(&read(session::SETTING).unwrap_or_default());
        if s.workspace.as_deref() == project {
            s
        } else {
            Session::default()
        }
    }

    /// Call before another folder is opened: remembers what is open in this one.
    pub(crate) fn leave_project(&mut self, window: &Window, cx: &App) {
        self.save_session(window, cx);
        // Tabs still being reopened belong to the folder that is left (see `reopen_tabs`).
        self.restoring = false;
    }

    /// Call after another folder was opened: closes the tabs and chats of the one before and
    /// brings back those of this one. `from`: the project that was open.
    pub(crate) fn enter_project(
        &mut self,
        from: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = self.project();
        if from == project {
            return;
        }
        self.load_project_look(cx);
        let chat_was_open = self.chat_visible();
        // Files opened before any folder was stay open.
        if from.is_some() {
            self.close_left_tabs(cx);
        }
        let s = if self.settings.bool("restore_workspace") {
            self.load_session(project.as_deref())
        } else {
            Session::default()
        };
        self.switch_new_chat_draft(from.as_deref(), window, cx);
        self.restore_files(&s, window, cx);
        let shown = (self.show_chat, self.welcome_chat);
        self.show_project_chats(&s, window, cx);
        (self.show_chat, self.welcome_chat) = shown;
        if chat_was_open {
            self.open_chat_pane();
        }
        cx.notify();
    }

    fn close_left_tabs(&mut self, cx: &mut Context<Self>) {
        let to = self.workspace.clone().filter(|_| self.remote.is_none());
        let mut unsaved = 0;
        for i in (0..self.tabs.len()).rev() {
            let t = &self.tabs[i];
            if !tab_stays(&t.path, t.dirty, to.as_deref()) {
                self.forget_tab(i, cx);
            } else if !is_untitled(&t.path) && !to.as_ref().is_some_and(|d| t.path.starts_with(d)) {
                unsaved += 1;
            }
        }
        self.closed_tabs.clear();
        self.pending_close = None;
        self.info_notice = match unsaved {
            0 => return,
            1 => "Kept 1 file from the other folder open because it has unsaved changes.".into(),
            n => format!(
                "Kept {n} files from the other folder open because they have unsaved changes."
            ),
        };
    }

    /// Replaces the chat tabs by those of session `s`. Replies that are running go on.
    pub(super) fn show_project_chats(
        &mut self,
        s: &Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut tabs: Vec<chat_tabs::ChatTab> = Vec::new();
        let project = self.project();
        for id in &s.chats {
            // One of another project was only looked at here.
            let folder = self.db.chat_folder(*id).ok().flatten();
            if folder.is_some() && !listed(folder.as_deref(), project.as_deref()) {
                continue;
            }
            if let Ok(Some(title)) = self.db.chat_title(*id) {
                tabs.push(chat_tabs::ChatTab {
                    id: Some(*id),
                    title,
                });
            }
        }
        // Written by 0.1.24 and older.
        for (id, text, files, queued) in &s.unsent {
            // A chat shown since the start has the newer version in memory.
            let known =
                *id == self.current || self.parked.contains_key(id) || self.knows_draft(*id);
            let Some(chat_id) = id.filter(|_| !known && tabs.iter().any(|t| t.id == *id)) else {
                continue;
            };
            let draft = chat_tabs::ParkedChat {
                text: text.clone(),
                files: files.clone(),
                ..Default::default()
            };
            self.parked.insert(*id, draft);
            let queued = queued.iter().cloned();
            self.queued.extend(queued.map(|(text, files)| Queued {
                chat_id,
                text,
                files,
            }));
        }
        let last = tabs.last().and_then(|t| t.id);
        let to = s.chat.and_then(|id| {
            tabs.iter()
                .find(|t| t.id == Some(id))
                .map_or(last, |t| t.id)
        });
        let screen = self.screen;
        self.show_chat_tab(to, window, cx);
        self.screen = screen;
        // Same chat as before, now seen from another project.
        self.update_chat_home();
        let draft = self
            .parked
            .get(&None)
            .is_some_and(|p| !p.text.trim().is_empty() || !p.files.is_empty());
        if to.is_none() || draft {
            tabs.push(chat_tabs::ChatTab {
                id: None,
                title: chat_tabs::NEW_CHAT.into(),
            });
        }
        self.open_chats = tabs;
    }

    /// Closes the open local folder; the window stays.
    pub(crate) fn close_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.is_some() {
            self.disconnect_remote(window, cx);
            return;
        }
        let Some(from) = self.project() else {
            return;
        };
        self.leave_project(window, cx);
        self.workspace = None;
        let _ = self.db.set_setting("workspace", "");
        self.tree.clear();
        self.expanded.clear();
        self.tree_selected = None;
        self.git = None;
        self.sidebar_to_files();
        self.enter_project(Some(from), window, cx);
        self.lsp_sync(window, cx);
        cx.notify();
    }

    pub(crate) fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.is_some() {
            self.editor_notice =
                "Disconnect from the server first to open files of this computer.".into();
            cx.notify();
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.screen = Screen::Workbench;
                for p in paths {
                    this.open_file_at(p, None, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn pick_folder_for_new_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open in new window".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            if let Some(dir) = paths.into_iter().next() {
                this.update(cx, |this, cx| this.new_window(Some(&dir), cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Opens another window, empty or with `folder`.
    pub(crate) fn new_window(&mut self, folder: Option<&Path>, cx: &mut Context<Self>) {
        if let Err(e) = crate::terminal_command::open_window(folder) {
            self.notice = format!("Could not open a new window: {e}");
            cx.notify();
        }
    }

    /// The recent folders as menu items; Ctrl (Cmd) + click opens one in a new window.
    fn recent_items(&self, me: &WeakEntity<Self>) -> Vec<PopupMenuItem> {
        let open = self.project();
        // Read again: other windows add to the list too.
        let recent = self.read_recent();
        let others = recent.iter().filter(|p| Some(*p) != open.as_ref());
        others
            .take(RECENT_SHOWN)
            .map(|path| {
                let (name, parent) = crate::recent::split_label(path);
                let (me, dir) = (me.clone(), PathBuf::from(path));
                PopupMenuItem::new(format!("{name}  ({parent})"))
                    .icon(Icon::new(IconName::Folder))
                    .on_click(move |ev, window, cx| {
                        let other_window = ev.modifiers().secondary(cx);
                        me.update(cx, |this, cx| {
                            if other_window {
                                this.new_window(Some(&dir), cx);
                            } else {
                                this.open_recent(dir.clone(), window, cx);
                            }
                        })
                        .ok();
                    })
            })
            .collect()
    }

    /// The File menu and the open folder's own menu, for the title bar.
    pub(crate) fn project_menus(&self, title: String, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        let (has_folder, has_tab) = (self.workspace.is_some(), !self.tabs.is_empty());
        let file = Button::new("file-menu")
            .ghost()
            .small()
            .flex_shrink_0()
            .label("File")
            .dropdown_menu(move |menu, _w, _cx| {
                let menu = menu
                    .menu("New untitled file", Box::new(NewUntitledFile))
                    .menu_with_disabled("New file", Box::new(NewFile), !has_folder)
                    .menu("New window", Box::new(NewWindow))
                    .separator()
                    .menu("Open file…", Box::new(OpenFile));
                open_items(menu)
                    .separator()
                    .menu_with_disabled("Save", Box::new(Save), !has_tab)
                    .menu_with_disabled("Save as…", Box::new(SaveAs), !has_tab)
                    .separator()
                    .menu_with_disabled("Close tab", Box::new(CloseTab), !has_tab)
                    .menu_with_disabled("Close folder", Box::new(CloseFolder), !has_folder)
                    .separator()
                    .menu("Settings", Box::new(ShowSettings))
            });
        let folder = Button::new("folder-menu")
            .ghost()
            .small()
            .min_w_0()
            .max_w_full()
            .icon(Icon::new(IconName::FolderOpen))
            .label(title)
            .dropdown_caret(true)
            .tooltip("Open or switch folder")
            .dropdown_menu(move |menu, _w, cx| {
                let mut menu = open_items(menu);
                let recent = me
                    .upgrade()
                    .map(|this| this.read(cx).recent_items(&me))
                    .unwrap_or_default();
                if !recent.is_empty() {
                    let hint = if cfg!(target_os = "macos") {
                        "Recent (⌘+click: new window)"
                    } else {
                        "Recent (Ctrl+click: new window)"
                    };
                    menu = menu.separator().label(hint);
                    for item in recent {
                        menu = menu.item(item);
                    }
                }
                menu.separator().menu_with_disabled(
                    "Close folder",
                    Box::new(CloseFolder),
                    !has_folder,
                )
            });
        div()
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .gap_1()
            .child(file)
            .child(folder)
    }

    /// Says that the chat on screen belongs to another folder than the open one.
    pub(crate) fn other_project_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dir = self.chat_home.clone()?;
        let text = format!(
            "This chat belongs to “{}” and works there.",
            file_name(&dir)
        );
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(
                    Button::new("chat-open-folder")
                        .xsmall()
                        .ghost()
                        .label("Open folder")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let chat = this.current;
                            this.set_workspace(dir.clone(), window, cx);
                            if let Some(id) = chat.filter(|_| this.workspace.as_ref() == Some(&dir))
                            {
                                this.select_chat(id, window, cx);
                            }
                        })),
                )
                .into_any_element(),
        )
    }
}

fn open_items(menu: PopupMenu) -> PopupMenu {
    menu.menu("Open folder…", Box::new(OpenFolder)).menu(
        "Open folder in new window…",
        Box::new(OpenFolderInNewWindow),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn the_same_path_on_a_server_is_another_project() {
        let p = Path::new("/srv/app");
        assert_eq!(key(p, None), "/srv/app");
        assert_eq!(key(p, Some("me@box")), "ssh:me@box:/srv/app");
        assert_eq!(label(&key(p, Some("me@box"))), "app");
    }

    #[core::prelude::v1::test]
    fn only_the_open_projects_chats_are_listed() {
        assert!(listed(Some("/a"), Some("/a")));
        assert!(!listed(Some("/b"), Some("/a")));
        assert!(!listed(None, Some("/a")));
        assert!(listed(Some("/b"), None));
        assert!(listed(None, None));
    }

    #[core::prelude::v1::test]
    fn unsaved_tabs_and_tabs_of_the_new_folder_stay() {
        let to = Some(Path::new("/p/sub"));
        assert!(!tab_stays(Path::new("/p/a.rs"), false, to));
        assert!(tab_stays(Path::new("/p/a.rs"), true, to));
        assert!(tab_stays(Path::new("/p/sub/b.rs"), false, to));
        assert!(!tab_stays(Path::new("/p/subway/b.rs"), false, to));
        assert!(!tab_stays(Path::new("/p/a.rs"), false, None));
    }
}
