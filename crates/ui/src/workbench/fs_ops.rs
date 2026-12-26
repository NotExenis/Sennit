//! Creating, renaming and deleting (to the trash) files and folders from the tree.
use super::files::file_name;
use super::{FsKind, FsPrompt, SidebarMode, Workbench};
use crate::bridge;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::*;
use gpui_kit::*;
use std::path::Path;

/// A file or folder name typed by the user: one path component, nothing sneaky.
pub(crate) fn validate_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        Err("Enter a name.")
    } else if name == "." || name == ".." {
        Err("That name is not allowed.")
    } else if name.contains('/') || name.contains('\\') || name.contains('\0') {
        Err("A name cannot contain slashes.")
    } else {
        Ok(())
    }
}

/// Whether a file or folder named exactly like `dest` already exists. On a case-insensitive
/// filesystem `try_exists("README.md")` is true when only `readme.md` is there, which would
/// make renaming a file to another case impossible, so the folder listing decides.
pub(crate) async fn name_taken(dest: &Path) -> bool {
    if !tokio::fs::try_exists(dest).await.unwrap_or(false) {
        return false;
    }
    let (Some(dir), Some(name)) = (dest.parent(), dest.file_name()) else {
        return true;
    };
    let Ok(mut rd) = tokio::fs::read_dir(dir).await else {
        return true;
    };
    while let Ok(Some(e)) = rd.next_entry().await {
        if e.file_name() == name {
            return true;
        }
    }
    false
}

/// What is being dragged in the file tree.
#[derive(Clone)]
pub(crate) struct DraggedPath {
    pub path: std::path::PathBuf,
}

/// The small label that follows the pointer while dragging.
pub(crate) struct DragGhost {
    pub name: String,
    /// Where the row was grabbed.
    pub grab: Point<Pixels>,
}

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        crate::widgets::at_pointer(
            self.grab,
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_sm()
                .text_color(theme.foreground)
                .child(self.name.clone()),
        )
    }
}

/// Where `from` ends up when dropped into the folder `dir`, or why it cannot go there.
/// `None` means nothing to do (already in that folder).
pub(crate) fn move_destination(
    root: &Path,
    from: &Path,
    dir: &Path,
) -> Result<Option<std::path::PathBuf>, String> {
    if from == root || !from.starts_with(root) || !dir.starts_with(root) {
        return Err("Files can only be moved inside the open folder.".into());
    }
    if dir.starts_with(from) {
        return Err("A folder cannot be moved into itself.".into());
    }
    if from.parent() == Some(dir) {
        return Ok(None);
    }
    let Some(name) = from.file_name() else {
        return Err("That cannot be moved.".into());
    };
    Ok(Some(dir.join(name)))
}

impl Workbench {
    /// Moves a file or folder into `dir` (drag and drop in the tree). Never overwrites.
    pub(crate) fn move_into(
        &mut self,
        from: std::path::PathBuf,
        dir: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.workspace.clone() else {
            return;
        };
        let to = match move_destination(&root, &from, &dir) {
            Ok(Some(to)) => to,
            Ok(None) => return,
            Err(e) => {
                self.editor_notice = e;
                cx.notify();
                return;
            }
        };
        let source_dir = from.parent().map(Path::to_path_buf);
        let (f, t) = (from.clone(), to.clone());
        let remote = self.remote.clone();
        self.run_fs_op(
            window,
            cx,
            async move {
                if let Some(r) = remote {
                    return r
                        .rename(&f.to_string_lossy(), &t.to_string_lossy())
                        .await
                        .map_err(|e| format!("Could not move: {e}"));
                }
                if name_taken(&t).await {
                    return Err(format!("“{}” already exists there.", file_name(&t)));
                }
                tokio::fs::rename(&f, &t)
                    .await
                    .map_err(|e| format!("Could not move: {e}"))
            },
            move |this, window, cx| {
                this.retarget_paths(&from, &to);
                this.tree_selected = Some(to.clone());
                this.expanded.insert(dir.clone());
                for d in source_dir.into_iter().chain([dir]) {
                    this.load_dir(d, window, cx);
                }
            },
        );
    }

    /// After `from` moved to `to`: open tabs and expanded folders follow it.
    pub(crate) fn retarget_paths(&mut self, from: &Path, to: &Path) {
        for t in &mut self.tabs {
            if let Ok(rest) = t.path.strip_prefix(from) {
                t.path = to.join(rest);
            }
        }
        self.expanded = self
            .expanded
            .iter()
            .map(|e| match e.strip_prefix(from) {
                Ok(rest) => to.join(rest),
                Err(_) => e.clone(),
            })
            .collect();
    }

    pub(crate) fn begin_fs(&mut self, kind: FsKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.workspace.clone() else {
            self.editor_notice = "Open a folder first.".into();
            cx.notify();
            return;
        };
        // The tree, where the name is typed, is part of the editor.
        self.leave_agent_view(cx);
        let sel = self.tree_selected.clone();
        let base = match &sel {
            Some(p) if self.path_is_dir(p) => p.clone(),
            Some(p) => p
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.clone()),
            None => root.clone(),
        };
        let existing = sel.filter(|p| *p != root);
        let prompt = match kind {
            FsKind::NewFile => FsPrompt::NewFile { dir: base },
            FsKind::NewFolder => FsPrompt::NewFolder { dir: base },
            FsKind::Rename | FsKind::Delete => {
                let Some(path) = existing else {
                    self.editor_notice = "Select a file or folder in the tree first.".into();
                    cx.notify();
                    return;
                };
                if matches!(kind, FsKind::Rename) {
                    FsPrompt::Rename { path }
                } else {
                    FsPrompt::Delete { path }
                }
            }
        };
        let initial = match &prompt {
            FsPrompt::Rename { path } => file_name(path),
            _ => String::new(),
        };
        self.fs_input
            .update(cx, |s, cx| s.set_value(initial, window, cx));
        if !matches!(prompt, FsPrompt::Delete { .. }) {
            self.fs_input.update(cx, |s, cx| s.focus(window, cx));
        }
        self.fs_prompt = Some(prompt);
        self.sidebar = SidebarMode::Files;
        self.editor_notice.clear();
        // Local deletes go to the trash and can skip the question (a server delete never does).
        if matches!(self.fs_prompt, Some(FsPrompt::Delete { .. }))
            && self.remote.is_none()
            && !self.settings.bool("confirm_delete")
        {
            self.confirm_fs(window, cx);
            return;
        }
        cx.notify();
    }

    pub(crate) fn cancel_fs(&mut self, cx: &mut Context<Self>) {
        self.fs_prompt = None;
        cx.notify();
    }

    pub(crate) fn confirm_fs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.fs_prompt.clone() else {
            return;
        };
        let Some(root) = self.workspace.clone() else {
            return;
        };
        let name = self.fs_input.read(cx).value().trim().to_string();
        let fail = |this: &mut Self, msg: String, cx: &mut Context<Self>| {
            this.editor_notice = msg;
            cx.notify();
        };

        match prompt {
            FsPrompt::NewFile { dir } | FsPrompt::NewFolder { dir } => {
                if let Err(e) = validate_name(&name) {
                    return fail(self, e.into(), cx);
                }
                let is_file = matches!(self.fs_prompt, Some(FsPrompt::NewFile { .. }));
                let path = dir.join(&name);
                let p = path.clone();
                let remote = self.remote.clone();
                self.run_fs_op(
                    window,
                    cx,
                    async move {
                        if let Some(r) = remote {
                            let ps = p.to_string_lossy().into_owned();
                            return if is_file {
                                r.create_file(&ps).await
                            } else {
                                r.create_dir(&ps).await
                            }
                            .map_err(|e| format!("Could not create “{}”: {e}", file_name(&p)));
                        }
                        if is_file {
                            tokio::fs::OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .open(&p)
                                .await
                                .map(|_| ())
                        } else {
                            tokio::fs::create_dir(&p).await
                        }
                        .map_err(|e| format!("Could not create “{}”: {e}", file_name(&p)))
                    },
                    move |this, window, cx| {
                        this.expanded.insert(dir.clone());
                        this.load_dir(dir.clone(), window, cx);
                        this.tree_selected = Some(path.clone());
                        if is_file {
                            this.open_file(path.clone(), window, cx);
                        }
                    },
                );
            }
            FsPrompt::Rename { path } => {
                if let Err(e) = validate_name(&name) {
                    return fail(self, e.into(), cx);
                }
                let Some(parent) = path.parent().map(Path::to_path_buf) else {
                    return;
                };
                let to = parent.join(&name);
                if to == path {
                    return self.cancel_fs(cx);
                }
                let (from, dest) = (path.clone(), to.clone());
                let remote = self.remote.clone();
                self.run_fs_op(
                    window,
                    cx,
                    async move {
                        if let Some(r) = remote {
                            return r
                                .rename(&from.to_string_lossy(), &dest.to_string_lossy())
                                .await
                                .map_err(|e| format!("Could not rename: {e}"));
                        }
                        if name_taken(&dest).await {
                            return Err(format!("“{}” already exists.", file_name(&dest)));
                        }
                        tokio::fs::rename(&from, &dest)
                            .await
                            .map_err(|e| format!("Could not rename: {e}"))
                    },
                    move |this, window, cx| {
                        this.retarget_paths(&path, &to);
                        this.tree_selected = Some(to.clone());
                        this.load_dir(parent.clone(), window, cx);
                    },
                );
            }
            FsPrompt::Delete { path } => {
                if path == root || !path.starts_with(&root) {
                    return fail(self, "Refusing to delete that.".into(), cx);
                }
                if self
                    .tabs
                    .iter()
                    .any(|t| t.dirty && t.path.starts_with(&path))
                {
                    return fail(
                        self,
                        "Save or close the unsaved files inside it first.".into(),
                        cx,
                    );
                }
                let p = path.clone();
                let remote = self.remote.clone();
                self.run_fs_op(
                    window,
                    cx,
                    async move {
                        if let Some(r) = remote {
                            return r
                                .delete(&p.to_string_lossy())
                                .await
                                .map_err(|e| format!("Could not delete: {e}"));
                        }
                        tokio::task::spawn_blocking(move || {
                            trash::delete(&p).map_err(|e| format!("Could not move to trash: {e}"))
                        })
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r)
                    },
                    move |this, window, cx| {
                        let removed: Vec<usize> = (0..this.tabs.len())
                            .filter(|&i| this.tabs[i].path.starts_with(&path))
                            .collect();
                        this.tabs.retain(|t| !t.path.starts_with(&path));
                        this.active = super::files::active_after_removing(
                            this.active,
                            &removed,
                            this.tabs.len(),
                        );
                        this.tree_selected = None;
                        if let Some(parent) = path.parent() {
                            this.load_dir(parent.to_path_buf(), window, cx);
                        }
                    },
                );
            }
        }
    }

    /// Runs a filesystem operation off-thread; on success clears the prompt and runs `done`.
    pub(crate) fn run_fs_op(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: impl std::future::Future<Output = Result<(), String>> + Send + 'static,
        done: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(op).await.and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(()) => {
                        this.fs_prompt = None;
                        this.editor_notice.clear();
                        done(this, window, cx);
                    }
                    Err(e) => {
                        this.flag_if_lost(&e);
                        this.editor_notice = e;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The inline prompt shown above the tree while an operation is pending.
    pub(crate) fn view_fs_prompt(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let prompt = self.fs_prompt.as_ref()?;
        let theme = cx.theme().clone();
        let (title, confirm_label, needs_input) = match prompt {
            FsPrompt::NewFile { dir } => {
                (format!("New file in {}", file_name(dir)), "Create", true)
            }
            FsPrompt::NewFolder { dir } => {
                (format!("New folder in {}", file_name(dir)), "Create", true)
            }
            FsPrompt::Rename { path } => (format!("Rename {}", file_name(path)), "Rename", true),
            FsPrompt::Delete { path } if self.remote.is_some() => (
                format!("Permanently delete “{}” on the server?", file_name(path)),
                "Delete",
                false,
            ),
            FsPrompt::Delete { path } => (
                format!("Move “{}” to the trash?", file_name(path)),
                "Move to trash",
                false,
            ),
        };
        let mut col = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(title),
            );
        if needs_input {
            col = col.child(Input::new(&self.fs_input));
        }
        let confirm = Button::new("fs-confirm")
            .xsmall()
            .label(confirm_label)
            .on_click(cx.listener(|this, _, window, cx| this.confirm_fs(window, cx)));
        let confirm = if needs_input {
            confirm.primary()
        } else {
            confirm.danger()
        };
        Some(
            col.child(
                div().flex().gap_2().child(confirm).child(
                    Button::new("fs-cancel")
                        .xsmall()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _w, cx| this.cancel_fs(cx))),
                ),
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{move_destination, validate_name};
    use std::path::Path;

    #[core::prelude::v1::test]
    fn moves_stay_inside_the_folder_and_never_into_themselves() {
        let root = Path::new("/w");
        let mv = |f: &str, d: &str| move_destination(root, Path::new(f), Path::new(d));
        assert_eq!(
            mv("/w/a.txt", "/w/src").unwrap(),
            Some("/w/src/a.txt".into())
        );
        assert_eq!(mv("/w/src/a.txt", "/w").unwrap(), Some("/w/a.txt".into()));
        assert_eq!(mv("/w/a.txt", "/w").unwrap(), None);
        assert!(mv("/w/src", "/w/src/deep").is_err());
        assert!(mv("/w/src", "/w/src").is_err());
        assert!(mv("/w", "/w/src").is_err());
        assert!(mv("/w/a.txt", "/elsewhere").is_err());
        assert!(mv("/other/a.txt", "/w").is_err());
    }

    #[core::prelude::v1::test]
    fn only_the_exact_name_counts_as_taken() {
        let d = std::env::temp_dir().join(format!("fs-ops-taken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("readme.md"), "x").unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        assert!(rt.block_on(super::name_taken(&d.join("readme.md"))));
        // Only a case variant exists: free on every filesystem.
        assert!(!rt.block_on(super::name_taken(&d.join("README.md"))));
        assert!(!rt.block_on(super::name_taken(&d.join("other.md"))));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[core::prelude::v1::test]
    fn names_are_validated() {
        assert!(validate_name("main.rs").is_ok());
        assert!(validate_name(".gitignore").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("..").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("a\\b").is_err());
    }
}
