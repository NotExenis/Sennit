//! Keeping copies of unsaved edits (`crate::recovery`), bringing them back after a crash, and
//! opening the files the app was started with (`crate::launch`).

use super::files::{file_name, load_for_tab, Opened};
use super::{Screen, Workbench};
use crate::bridge;
use crate::encoding::Encoding;
use crate::indent::FileStyle;
use crate::launch::{self, Launch};
use crate::recovery::{key, Backup, Store};
use gpui_kit::component::input::Position;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

/// Which text of a tab a copy holds.
pub(crate) type CopyMark = (EntityId, u64, Encoding);

/// The copies this window keeps.
#[derive(Default)]
pub(crate) struct Recovery {
    /// `None` until the folder is ready (or when it could not be made).
    store: Option<Arc<Mutex<Store>>>,
    /// The copies on disk by key; `None` for one just taken over from a crashed app.
    kept: HashMap<String, Option<CopyMark>>,
    busy: bool,
    /// Copies of files on servers that are not connected yet.
    waiting: Vec<Backup>,
}

/// A local file's state on disk, to tell whether it changed since the copy was made.
fn disk_stamp(modified: std::time::SystemTime, len: u64) -> String {
    let t = modified
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{len} {t}")
}

/// `“a”, “b” and 3 more`.
fn name_list(names: &[String]) -> String {
    let mut out = names
        .iter()
        .take(3)
        .map(|n| format!("“{n}”"))
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > 3 {
        out.push_str(&format!(" and {} more", names.len() - 3));
    }
    out
}

impl Workbench {
    /// At startup, once the last session's tabs are back: brings back unsaved edits from an
    /// app that crashed, then opens the files the app was started with, and from then on
    /// those other starts hand over.
    pub(crate) fn start_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.root.join("unsaved");
        cx.spawn_in(window, async move |this, cx| {
            let opened = bridge::run(async move {
                tokio::task::spawn_blocking(move || Store::open(&dir).map_err(|e| e.to_string()))
                    .await
                    .map_err(|e| e.to_string())
            })
            .await
            .and_then(|r| r)
            .and_then(|r| r);
            while this.read_with(cx, |this, _| this.restoring).unwrap_or(false) {
                cx.background_executor()
                    .timer(Duration::from_millis(30))
                    .await;
            }
            let mut local = Vec::new();
            this.update(cx, |this, cx| match opened {
                Ok((store, found)) => {
                    this.recovery.store = Some(Arc::new(Mutex::new(store)));
                    let (remote, here) = found.into_iter().partition(|b| b.host.is_some());
                    this.recovery.waiting = remote;
                    local = here;
                    if let Some(b) = this.recovery.waiting.first() {
                        this.info_notice = format!(
                            "There are unsaved changes to files on {}. They come back when you connect to it.",
                            b.host.as_deref().unwrap_or_default()
                        );
                        cx.notify();
                    }
                }
                Err(e) => {
                    this.info_notice =
                        format!("Unsaved edits can't be kept safe against a crash: {e}");
                    cx.notify();
                }
            })
            .ok();
            let read = read_all(None, &local).await;
            this.update_in(cx, |this, window, cx| this.bring_back(local, read, window, cx))
                .ok();
            let Some(mut requests) = launch::receiver() else {
                return;
            };
            while let Some(l) = requests.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.open_launch(l, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Opens what the app was started with, or what a later start handed over.
    fn open_launch(&mut self, l: Launch, window: &mut Window, cx: &mut Context<Self>) {
        if l.talk {
            self.talk_to_assistant(window, cx);
            return;
        }
        window.activate_window();
        if let Some(dir) = l.folder {
            self.set_workspace(dir, window, cx);
        }
        if self.remote.is_some() {
            if !l.files.is_empty() {
                self.editor_notice =
                    "Disconnect from the server first to open files of this computer.".into();
                cx.notify();
            }
            return;
        }
        for f in l.files {
            self.screen = Screen::Workbench;
            self.open_file_at(f.path, f.line, window, cx);
        }
        if let Some(chat) = l.chat {
            self.start_launch_chat(chat, window, cx);
        }
    }

    /// The server's folder is open: brings back unsaved edits to its files.
    pub(crate) fn recover_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.remote.clone() else {
            return;
        };
        let label = session.label();
        let (mine, rest) = std::mem::take(&mut self.recovery.waiting)
            .into_iter()
            .partition::<Vec<_>, _>(|b| b.host.as_deref() == Some(label.as_str()));
        self.recovery.waiting = rest;
        if mine.is_empty() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let read = read_all(Some(session), &mine).await;
            this.update_in(cx, |this, window, cx| {
                if this.remote.as_ref().is_some_and(|r| r.label() == label) {
                    this.bring_back(mine, read, window, cx);
                } else {
                    this.recovery.waiting.extend(mine);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Shows each copy in a tab with unsaved edits. `read` is what the files hold now.
    fn bring_back(
        &mut self,
        copies: Vec<Backup>,
        read: Vec<OnDisk>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.tabs.get(self.active).map(|t| t.path.clone());
        let (mut back, mut moved_on) = (Vec::new(), Vec::new());
        for (b, disk) in copies.into_iter().zip(read) {
            let style = match disk.file {
                // The edits were saved after all: nothing to bring back.
                Some(Opened::Text(text, enc, _)) if text == b.text && enc == b.encoding => {
                    self.recovery.kept.entry(b.key()).or_insert(None);
                    continue;
                }
                Some(Opened::Text(_, _, style)) => style,
                _ => FileStyle::default(),
            };
            let name = file_name(&b.path);
            self.recovery.kept.entry(b.key()).or_insert(None);
            match self.tabs.iter().position(|t| t.path == b.path) {
                // Edited again already.
                Some(i) if self.tabs[i].dirty => continue,
                Some(i) => {
                    let editor = self.tabs[i].editor.clone();
                    editor.update(cx, |e, cx| e.set_value(b.text.clone(), window, cx));
                }
                None => self.add_tab(
                    b.path.clone(),
                    Opened::Text(b.text.clone(), b.encoding, style),
                    None,
                    false,
                    window,
                    cx,
                ),
            }
            let Some(t) = self.tabs.iter_mut().find(|t| t.path == b.path) else {
                continue;
            };
            t.encoding = b.encoding;
            t.dirty = true;
            t.preview = false;
            t.edit_gen += 1;
            if b.host.is_some() {
                // The version that was edited, so saving notices a change on the server.
                t.stamp = b.stamp.clone().map(remote::FileStamp);
            } else if b.stamp.is_some() && b.stamp != disk.stamp {
                moved_on.push(name.clone());
            }
            let editor = t.editor.clone();
            editor.update(cx, |e, cx| {
                e.set_cursor_position(Position::new(b.line, b.col), window, cx)
            });
            self.lsp_edited(editor.entity_id(), window, cx);
            back.push(name);
        }
        if let Some(i) = active.and_then(|p| self.tabs.iter().position(|t| t.path == p)) {
            self.active = i;
        }
        if !back.is_empty() {
            self.info_notice = format!(
                "Brought back unsaved changes in {}. Save to keep them, or close the tab to discard them.",
                name_list(&back)
            );
            cx.notify();
        }
        if !moved_on.is_empty() {
            self.editor_notice = format!(
                "On disk, {} changed after your unsaved edits. Saving will overwrite that.",
                name_list(&moved_on)
            );
        }
    }

    /// Brings the copies on disk in step with the tabs: writes edits made since the last
    /// time, deletes copies of tabs that were saved or closed. Runs every two seconds.
    pub(crate) fn keep_unsaved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.recovery.store.clone().filter(|_| !self.recovery.busy) else {
            return;
        };
        let host = self.remote.as_ref().map(|r| r.label());
        let mut wanted = HashSet::new();
        let (mut changed, mut marks) = (Vec::new(), HashMap::new());
        for t in self.tabs.iter().filter(|t| t.dirty && t.image.is_none()) {
            let k = key(host.as_deref(), &t.path);
            wanted.insert(k.clone());
            let mark = (t.editor.entity_id(), t.edit_gen, t.encoding);
            if self.recovery.kept.get(&k) == Some(&Some(mark)) {
                continue;
            }
            let e = t.editor.read(cx);
            let pos = e.cursor_position();
            changed.push(Backup {
                path: t.path.clone(),
                host: host.clone(),
                text: e.value().to_string(),
                encoding: t.encoding,
                line: pos.line,
                col: pos.character,
                stamp: match &host {
                    Some(_) => t.stamp.as_ref().map(|s| s.0.clone()),
                    None => t.disk.map(|(m, len)| disk_stamp(m, len)),
                },
            });
            marks.insert(k, mark);
        }
        let gone: HashSet<String> = self
            .recovery
            .kept
            .keys()
            .filter(|k| !wanted.contains(*k))
            .cloned()
            .collect();
        if changed.is_empty() && gone.is_empty() {
            return;
        }
        self.recovery.busy = true;
        cx.spawn_in(window, async move |this, cx| {
            let deleted = gone.clone();
            let written = bridge::run(async move {
                tokio::task::spawn_blocking(move || match store.lock() {
                    Ok(mut s) => s.sync(&changed, &gone),
                    Err(_) => HashSet::new(),
                })
                .await
                .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            this.update(cx, |this, _| {
                let r = &mut this.recovery;
                r.busy = false;
                r.kept.retain(|k, _| !deleted.contains(k));
                for (k, mark) in marks {
                    if written.contains(&k) {
                        r.kept.insert(k, Some(mark));
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// The window closes and unsaved edits, if any, were given up: forget their copies.
    pub(crate) fn drop_copies(&mut self) {
        let Some(store) = &self.recovery.store else {
            return;
        };
        let host = self.remote.as_ref().map(|r| r.label());
        // Every tab, as a copy may be on its way to the disk right now.
        let gone = self
            .tabs
            .iter()
            .map(|t| key(host.as_deref(), &t.path))
            .chain(self.recovery.kept.drain().map(|(k, _)| k))
            .collect();
        if let Ok(mut s) = store.lock() {
            s.close(&gone);
        }
    }

    /// Closing was called off after `drop_copies`: keep copies again.
    pub(crate) fn resume_copies(&mut self) {
        if let Some(Ok(mut s)) = self.recovery.store.as_ref().map(|s| s.lock()) {
            s.reopen();
        }
    }
}

/// What a file holds now (`None` = missing or unreadable).
struct OnDisk {
    file: Option<Opened>,
    /// Local files only.
    stamp: Option<String>,
}

async fn read_all(session: Option<Arc<remote::Session>>, copies: &[Backup]) -> Vec<OnDisk> {
    let paths: Vec<_> = copies.iter().map(|b| b.path.clone()).collect();
    let n = paths.len();
    let read = bridge::run(async move {
        let mut out = Vec::with_capacity(paths.len());
        for p in paths {
            let stamp = match (&session, tokio::fs::metadata(&p).await) {
                (None, Ok(m)) => m.modified().ok().map(|t| disk_stamp(t, m.len())),
                _ => None,
            };
            let file = load_for_tab(session.clone(), &p).await.ok().map(|r| r.0);
            out.push(OnDisk { file, stamp });
        }
        out
    })
    .await;
    // Even if reading failed as a whole, every copy still comes back.
    read.unwrap_or_else(|_| {
        (0..n)
            .map(|_| OnDisk {
                file: None,
                stamp: None,
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn lists_names_briefly() {
        let n = |k: usize| (0..k).map(|i| format!("f{i}")).collect::<Vec<_>>();
        assert_eq!(name_list(&n(1)), "“f0”");
        assert_eq!(name_list(&n(5)), "“f0”, “f1”, “f2” and 2 more");
    }
}
