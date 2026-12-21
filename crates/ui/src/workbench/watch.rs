//! Things that follow the disk while the app runs: the file tree, open tabs and git status
//! (all polled together from one timer), and quick open (Ctrl+P).
use super::files::file_name;
use super::Workbench;
use crate::bridge;
use gpui_kit::*;
use std::path::PathBuf;
use std::time::SystemTime;

/// Most files quick open lists.
const QUICK_OPEN_MAX: usize = 20_000;

impl Workbench {
    /// Runs every two seconds while the window is focused.
    pub(crate) fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _t = crate::perf::timer("tick (main thread part)", 2);
        // Also while unfocused: the window size can change then.
        self.save_session(window, cx);
        self.keep_unsaved(window, cx);
        crate::launch::set_accepting(self.remote.is_none());
        if !window.is_window_active() {
            return;
        }
        self.tick_count = self.tick_count.wrapping_add(1);
        if self.tick_count % 3 == 0 {
            self.poll_git(window, cx);
        }
        self.check_pending_clone(window, cx);
        self.poll_tabs(window, cx);
        self.refresh_gutter(window, cx);
        self.poll_tree(window, cx);
        self.poll_usage(window, cx);
    }

    /// Reads the git state of the open folder (local folders only).
    pub(crate) fn poll_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self
            .workspace
            .clone()
            .filter(|_| self.remote.is_none() && !self.git_polling)
        else {
            if self.remote.is_some() && self.git.take().is_some() {
                cx.notify();
            }
            return;
        };
        self.git_polling = true;
        cx.spawn_in(window, async move |this, cx| {
            let status = bridge::run(async move {
                tokio::task::spawn_blocking(move || crate::git::read_status(&dir))
                    .await
                    .ok()
                    .flatten()
            })
            .await
            .ok()
            .flatten();
            this.update_in(cx, |this, window, cx| {
                this.git_polling = false;
                if this.git != status {
                    this.git = status;
                    cx.notify();
                }
                this.refresh_scm_extras(cx);
                this.prefill_merge_message(window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Notices open files that changed on disk (a `git pull`, a formatter, another editor):
    /// clean tabs reload, tabs with unsaved edits get a warning instead.
    pub(crate) fn poll_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.is_some() || self.tabs.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = self.tabs.iter().map(|t| t.path.clone()).collect();
        cx.spawn_in(window, async move |this, cx| {
            let seen = bridge::run(async move {
                tokio::task::spawn_blocking(move || {
                    paths
                        .into_iter()
                        .map(|p| {
                            let meta = std::fs::metadata(&p)
                                .ok()
                                .and_then(|m| Some((m.modified().ok()?, m.len())));
                            (p, meta)
                        })
                        .collect::<Vec<(PathBuf, Option<(SystemTime, u64)>)>>()
                })
                .await
                .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            this.update_in(cx, |this, window, cx| {
                for (path, meta) in seen {
                    this.on_disk_state(path, meta, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn on_disk_state(
        &mut self,
        path: PathBuf,
        meta: Option<(SystemTime, u64)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.tabs.iter().position(|t| t.path == path) else {
            return;
        };
        let (previous, seen) = (self.tabs[i].disk, self.tabs[i].disk_seen);
        self.tabs[i].disk = meta;
        self.tabs[i].disk_seen = true;
        // The first look only records the state; after it, only a change matters (a file
        // deleted and then created again counts as a change).
        if !seen || previous == meta {
            return;
        }
        let dirty = self.tabs[i].dirty;
        match (meta, dirty) {
            (Some(_), false) => self.reload_if_different(path, window, cx),
            (Some(_), true) => {
                self.editor_notice = format!(
                    "“{}” changed on disk, and you have unsaved edits. Saving will overwrite it.",
                    file_name(&path)
                );
                cx.notify();
            }
            // Files vanish for a moment during a `git checkout` or another editor's save:
            // close the tab only if the file is still gone a little later.
            (None, false) => self.close_if_still_missing(path, window, cx),
            (None, true) => {
                self.editor_notice = format!(
                    "“{}” was deleted on disk. Saving will create it again.",
                    file_name(&path)
                );
                cx.notify();
            }
        }
    }

    fn close_if_still_missing(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            let p = path.clone();
            let gone = bridge::run(async move { !tokio::fs::try_exists(&p).await.unwrap_or(true) })
                .await
                .unwrap_or(false);
            if !gone {
                return; // back again: the next poll reloads it if it changed
            }
            this.update(cx, |this, cx| {
                if let Some(i) = this.tabs.iter().position(|t| t.path == path && !t.dirty) {
                    this.forget_tab(i, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Re-reads a clean tab's file and replaces the text only if it differs (so saving from
    /// here does not move the cursor).
    fn reload_if_different(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let p = path.clone();
            let res = bridge::run(async move { super::files::load_for_tab(None, &p).await })
                .await
                .and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                let Some(i) = this.tabs.iter().position(|t| t.path == path) else {
                    return;
                };
                if this.tabs[i].dirty {
                    return;
                }
                if let Ok((file, stamp)) = res {
                    this.reload_tab(i, file, stamp, window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- quick open ----

    /// Ctrl+P: pick a file of the open folder by typing part of its name.
    pub(crate) fn open_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(cx);
            return;
        }
        let Some(root) = self.workspace.clone() else {
            self.editor_notice = "Open a folder first.".into();
            cx.notify();
            return;
        };
        if self.remote.is_some() {
            self.editor_notice = "Go to file works on local folders.".into();
            cx.notify();
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let r = root.clone();
            let (files, cut) = bridge::run(async move {
                tokio::task::spawn_blocking(move || {
                    crate::workspace::list_files(&r, QUICK_OPEN_MAX)
                })
                .await
                .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            this.update_in(cx, |this, window, cx| {
                if this.palette.is_some() || this.workspace.as_ref() != Some(&root) {
                    return;
                }
                if cut {
                    this.notice = format!("Showing the first {QUICK_OPEN_MAX} files.");
                }
                this.palette_files = Some(files);
                this.toggle_palette(window, cx);
            })
            .ok();
        })
        .detach();
    }
}
