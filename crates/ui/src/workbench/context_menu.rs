//! The explorer's right-click menu (modelled on VS Code's) and the operations behind it:
//! cut/copy/paste/duplicate, copy path, reveal, open in terminal, find in folder. Also the
//! editor tabs' menu (close others, to the right, saved, all).
use super::files::file_name;
use super::{FsKind, SidebarMode, Workbench};
use crate::workspace;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// A file name that does not clash with `existing`: `a.txt` -> `a copy.txt` -> `a copy 2.txt`.
pub(crate) fn unique_name(existing: &HashSet<String>, name: &str) -> String {
    if !existing.contains(name) {
        return name.to_string();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let mut n = 1;
    loop {
        let candidate = if n == 1 {
            format!("{stem} copy{ext}")
        } else {
            format!("{stem} copy {n}{ext}")
        };
        if !existing.contains(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// What the menu needs to know about the row it was opened on (a snapshot from render time).
#[derive(Clone)]
pub(crate) struct MenuTarget {
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_root: bool,
    pub remote: bool,
    pub can_paste: bool,
    /// The path relative to the open folder (empty for the folder itself), as extension
    /// commands receive it; the full path when it is outside the folder.
    pub rel: String,
    /// Extension commands for the explorer menu: (extension id, command id, title).
    pub ext_items: Vec<(String, String, String)>,
}

type Action = fn(&mut Workbench, &Path, &mut Window, &mut Context<Workbench>);

/// A menu item that runs `action` on the path the menu was opened for.
fn action_item(
    t: &MenuTarget,
    me: &WeakEntity<Workbench>,
    label: &str,
    icon: IconName,
    action: Action,
) -> PopupMenuItem {
    let (me, path) = (me.clone(), t.path.clone());
    PopupMenuItem::new(label.to_string())
        .icon(Icon::new(icon))
        .on_click(move |_, window, cx| {
            me.update(cx, |this, cx| action(this, &path, window, cx))
                .ok();
        })
}

/// The "More" menu in the explorer's heading: what concerns the open folder as a whole.
pub(crate) fn build_root_menu(
    menu: PopupMenu,
    t: &MenuTarget,
    me: &WeakEntity<Workbench>,
) -> PopupMenu {
    let item =
        |label: &str, icon: IconName, action: Action| action_item(t, me, label, icon, action);
    let mut menu = menu
        .item(item("Refresh", IconName::RefreshCw, |w, _, win, cx| {
            w.refresh_tree(win, cx)
        }))
        .item(item("Collapse All", IconName::ChevronsUp, |w, _, _, cx| {
            w.collapse_all(cx)
        }))
        .separator()
        .item(
            item("Go Up One Folder", IconName::FolderUp, |w, _, win, cx| {
                w.workspace_up(win, cx)
            })
            .disabled(t.path.parent().is_none()),
        )
        .item(item("Copy Path", IconName::Link, |w, p, _, cx| {
            w.copy_path(p, false, cx)
        }));
    if t.remote {
        menu = menu.separator().item(item(
            "Trash on the Server…",
            IconName::Trash,
            |w, _, win, cx| w.show_remote_trash(win, cx),
        ));
    } else {
        menu = menu.item(item(
            "Reveal in File Manager",
            IconName::FolderSearch,
            |_, p, _, cx| cx.reveal_path(p),
        ));
    }
    menu
}

/// Builds the menu for a row (or, with `is_dir` and `is_root`, for the empty area).
pub(crate) fn build_menu(
    mut menu: PopupMenu,
    t: &MenuTarget,
    me: &WeakEntity<Workbench>,
) -> PopupMenu {
    let item =
        |label: &str, icon: IconName, action: Action| action_item(t, me, label, icon, action);
    if t.is_dir {
        menu = menu
            .item(item("New File…", IconName::FilePlus, |w, p, win, cx| {
                w.tree_selected = Some(p.to_path_buf());
                w.begin_fs(FsKind::NewFile, win, cx)
            }))
            .item(item(
                "New Folder…",
                IconName::FolderPlus,
                |w, p, win, cx| {
                    w.tree_selected = Some(p.to_path_buf());
                    w.begin_fs(FsKind::NewFolder, win, cx)
                },
            ))
            .separator();
    } else {
        menu = menu
            .item(item("Open", IconName::File, |w, p, win, cx| {
                w.open_file(p.to_path_buf(), win, cx)
            }))
            .separator();
    }
    if !t.is_root {
        menu = menu
            .item(item("Cut", IconName::Scissors, |w, p, _, cx| {
                w.set_clip(p, true, cx)
            }))
            .item(item("Copy", IconName::Copy, |w, p, _, cx| {
                w.set_clip(p, false, cx)
            }));
    }
    if t.is_dir && t.can_paste {
        menu = menu.item(item("Paste", IconName::ClipboardPaste, |w, p, win, cx| {
            w.paste_into(p.to_path_buf(), win, cx)
        }));
    }
    if !t.is_root {
        menu = menu
            .item(item("Duplicate", IconName::CopyPlus, |w, p, win, cx| {
                w.duplicate(p.to_path_buf(), win, cx)
            }))
            .separator();
    }
    if !t.is_root {
        menu = menu.item(item(
            "Send to Chat",
            IconName::MessageSquare,
            |w, p, _, cx| w.attach_from_tree(p, cx),
        ));
    }
    if !t.is_root {
        menu = menu
            .item(item("Copy Path", IconName::Link, |w, p, _, cx| {
                w.copy_path(p, false, cx)
            }))
            .item(item(
                "Copy Relative Path",
                IconName::Link2,
                |w, p, _, cx| w.copy_path(p, true, cx),
            ));
    }
    if !t.remote {
        menu = menu.item(item(
            "Reveal in File Manager",
            IconName::FolderSearch,
            |_, p, _, cx| cx.reveal_path(p),
        ));
    }
    menu = menu.item(item(
        "Open in Integrated Terminal",
        IconName::SquareTerminal,
        |w, p, win, cx| w.open_terminal_at(p, win, cx),
    ));
    if !t.ext_items.is_empty() {
        menu = menu.separator();
        for (ext, cmd, title) in &t.ext_items {
            let (me, ext, cmd, path) = (me.clone(), ext.clone(), cmd.clone(), t.rel.clone());
            menu = menu.item(
                PopupMenuItem::new(title.clone())
                    .icon(Icon::new(IconName::Puzzle))
                    .on_click(move |_, window, cx| {
                        let (ext, cmd, path) = (ext.clone(), cmd.clone(), path.clone());
                        me.update(cx, |this, cx| {
                            this.run_ext_command(ext, cmd, path, window, cx)
                        })
                        .ok();
                    }),
            );
        }
    }
    if t.is_dir {
        menu = menu
            .separator()
            .item(item(
                "Find in Folder…",
                IconName::Search,
                |w, p, win, cx| w.find_in_folder(p.to_path_buf(), win, cx),
            ))
            .item(item(
                "Open Folder as Root",
                IconName::FolderOpen,
                |w, p, win, cx| w.open_dir_as_root(p.to_path_buf(), win, cx),
            ))
            .item(item("Refresh", IconName::RefreshCw, |w, p, win, cx| {
                w.load_dir(p.to_path_buf(), win, cx)
            }))
            .item(item("Collapse All", IconName::ChevronsUp, |w, _, _, cx| {
                w.collapse_all(cx)
            }));
    }
    if t.remote {
        menu = menu.item(item(
            "Trash on the Server…",
            IconName::Trash,
            |w, _, win, cx| w.show_remote_trash(win, cx),
        ));
    }
    if !t.is_root {
        menu = menu
            .separator()
            .item(item("Rename…", IconName::Pencil, |w, p, win, cx| {
                w.tree_selected = Some(p.to_path_buf());
                w.begin_fs(FsKind::Rename, win, cx)
            }))
            .item(
                item("Delete", IconName::Trash, |w, p, win, cx| {
                    w.tree_selected = Some(p.to_path_buf());
                    w.begin_fs(FsKind::Delete, win, cx)
                })
                .danger(),
            );
    }
    menu
}

/// What the tab menu needs to know about the tab it was opened on.
#[derive(Clone)]
pub(crate) struct TabTarget {
    pub path: PathBuf,
    pub remote: bool,
    /// There are other tabs, and some of them are to its right.
    pub others: bool,
    pub right: bool,
}

/// The right-click menu of an editor tab. The tab is found again by its path when an item
/// is clicked, as the tabs may have moved since the menu opened.
pub(crate) fn build_tab_menu(
    menu: PopupMenu,
    t: &TabTarget,
    me: &WeakEntity<Workbench>,
) -> PopupMenu {
    use super::files::CloseWhich;
    let item = |label: &str, enabled: bool, action: Action| -> PopupMenuItem {
        let (me, path) = (me.clone(), t.path.clone());
        PopupMenuItem::new(label.to_string())
            .disabled(!enabled)
            .on_click(move |_, window, cx| {
                me.update(cx, |this, cx| action(this, &path, window, cx))
                    .ok();
            })
    };
    let mut menu = menu
        .item(item("Close", true, |w, p, win, cx| {
            if let Some(i) = w.tab_index(p) {
                w.close_tab(i, win, cx)
            }
        }))
        .item(item("Close Others", t.others, |w, p, _, cx| {
            if let Some(i) = w.tab_index(p) {
                w.close_tabs(CloseWhich::Others(i), cx)
            }
        }))
        .item(item("Close to the Right", t.right, |w, p, _, cx| {
            if let Some(i) = w.tab_index(p) {
                w.close_tabs(CloseWhich::Right(i), cx)
            }
        }))
        .item(item("Close Saved", true, |w, _, _, cx| {
            w.close_tabs(CloseWhich::Saved, cx)
        }))
        .item(item("Close All", true, |w, _, _, cx| {
            w.close_tabs(CloseWhich::All, cx)
        }))
        .separator();
    if crate::untitled::is_untitled(&t.path) {
        return menu.item(item("Save As…", true, |w, p, win, cx| {
            if let Some(i) = w.tab_index(p) {
                w.open_save_as(i, win, cx)
            }
        }));
    }
    menu = menu
        .item(item("Copy Path", true, |w, p, _, cx| {
            w.copy_path(p, false, cx)
        }))
        .item(item("Copy Relative Path", true, |w, p, _, cx| {
            w.copy_path(p, true, cx)
        }));
    if !t.remote {
        menu = menu.item(item("Reveal in File Manager", true, |_, p, _, cx| {
            cx.reveal_path(p)
        }));
    }
    menu
}

impl Workbench {
    fn tab_index(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|t| t.path == path)
    }

    /// The snapshot a tab's menu is built from.
    pub(crate) fn tab_target(&self, i: usize) -> Option<TabTarget> {
        Some(TabTarget {
            path: self.tabs.get(i)?.path.clone(),
            remote: self.remote.is_some(),
            others: self.tabs.len() > 1,
            right: i + 1 < self.tabs.len(),
        })
    }

    /// The snapshot a row's menu is built from.
    pub(crate) fn menu_target(&self, path: &Path, is_dir: bool) -> MenuTarget {
        MenuTarget {
            path: path.to_path_buf(),
            is_dir,
            is_root: self.workspace.as_deref() == Some(path),
            remote: self.remote.is_some(),
            can_paste: self.file_clip.is_some(),
            rel: self
                .workspace
                .as_deref()
                .and_then(|w| path.strip_prefix(w).ok())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned()),
            ext_items: self
                .ext
                .commands
                .iter()
                .filter(|c| c.cmd.menus.iter().any(|m| m == "explorer"))
                .filter(|c| super::ext_page::when_matches(c.cmd.when.as_deref(), path, is_dir))
                .map(|c| (c.ext_id.clone(), c.cmd.id.clone(), c.cmd.title.clone()))
                .collect(),
        }
    }

    fn set_clip(&mut self, path: &Path, cut: bool, cx: &mut Context<Self>) {
        self.file_clip = Some((path.to_path_buf(), cut));
        cx.notify();
    }

    fn copy_path(&mut self, path: &Path, relative: bool, cx: &mut Context<Self>) {
        let shown = if relative {
            self.workspace
                .as_deref()
                .and_then(|w| path.strip_prefix(w).ok())
                .unwrap_or(path)
        } else {
            path
        };
        cx.write_to_clipboard(ClipboardItem::new_string(shown.display().to_string()));
    }

    pub(crate) fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.expanded.clear();
        if let Some(w) = self.workspace.clone() {
            self.expanded.insert(w);
        }
        cx.notify();
    }

    pub(crate) fn open_terminal_at(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = if self.path_is_dir(path) {
            path.to_path_buf()
        } else {
            path.parent().map(Path::to_path_buf).unwrap_or_default()
        };
        self.pending_cwd = Some(dir);
        self.new_terminal_tab(window, cx);
        self.pending_cwd = None;
    }

    fn find_in_folder(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.search_scope = (self.workspace.as_ref() != Some(&dir)).then_some(dir);
        self.sidebar = SidebarMode::Search;
        self.reveal_agent_sidebar(cx);
        self.screen = super::Screen::Workbench;
        self.search_files_input
            .update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub(crate) fn paste_into(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some((src, cut)) = self.file_clip.clone() else {
            return;
        };
        self.transfer(src, dir, cut, window, cx);
    }

    fn duplicate(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = path.parent().map(Path::to_path_buf) {
            self.transfer(path, parent, false, window, cx);
        }
    }

    /// Copies (or, with `cut`, moves) `src` into the folder `dir`, picking a free name for copies.
    fn transfer(
        &mut self,
        src: PathBuf,
        dir: PathBuf,
        cut: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_dir = self.path_is_dir(&src);
        if is_dir && dir.starts_with(&src) {
            self.editor_notice = "A folder cannot be pasted into itself.".into();
            cx.notify();
            return;
        }
        let name = file_name(&src);
        let existing: HashSet<String> = self
            .tree
            .get(&dir)
            .map(|es| es.iter().map(|e| e.name.clone()).collect())
            .unwrap_or_default();
        let dest_name = if cut {
            if src.parent() == Some(dir.as_path()) {
                self.file_clip = None;
                cx.notify();
                return;
            }
            if existing.contains(&name) {
                self.editor_notice = format!("“{name}” already exists in that folder.");
                cx.notify();
                return;
            }
            name
        } else {
            unique_name(&existing, &name)
        };
        let dest = dir.join(&dest_name);
        let remote = self.remote.clone();
        let (s, d) = (src.clone(), dest.clone());
        let fut = async move {
            if let Some(r) = remote {
                let (from, to) = (s.to_string_lossy(), d.to_string_lossy());
                return if cut {
                    r.rename(&from, &to).await
                } else {
                    r.copy(&from, &to).await
                }
                .map_err(|e| format!("Could not paste: {e}"));
            }
            let res = tokio::task::spawn_blocking(move || {
                if cut {
                    // A move across filesystems falls back to copy + delete.
                    std::fs::rename(&s, &d).or_else(|_| {
                        workspace::copy_recursive(&s, &d)?;
                        if s.is_dir() {
                            std::fs::remove_dir_all(&s)
                        } else {
                            std::fs::remove_file(&s)
                        }
                    })
                } else {
                    workspace::copy_recursive(&s, &d)
                }
            })
            .await;
            match res {
                Ok(Ok(())) => Ok(()),
                Ok(Err(e)) => Err(format!("Could not paste: {e}")),
                Err(e) => Err(e.to_string()),
            }
        };
        self.run_fs_op(window, cx, fut, move |this, window, cx| {
            this.expanded.insert(dir.clone());
            this.load_dir(dir.clone(), window, cx);
            if cut {
                this.retarget_paths(&src, &dest);
                if let Some(parent) = src.parent() {
                    this.load_dir(parent.to_path_buf(), window, cx);
                }
                this.file_clip = None;
            }
            this.tree_selected = Some(dest.clone());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> HashSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[core::prelude::v1::test]
    fn picks_a_free_name_for_copies() {
        assert_eq!(unique_name(&set(&[]), "a.txt"), "a.txt");
        assert_eq!(unique_name(&set(&["a.txt"]), "a.txt"), "a copy.txt");
        assert_eq!(
            unique_name(&set(&["a.txt", "a copy.txt"]), "a.txt"),
            "a copy 2.txt"
        );
        assert_eq!(unique_name(&set(&["src"]), "src"), "src copy");
        assert_eq!(unique_name(&set(&[".env"]), ".env"), ".env copy");
        assert_eq!(
            unique_name(&set(&["a.tar.gz"]), "a.tar.gz"),
            "a.tar copy.gz"
        );
    }
}
