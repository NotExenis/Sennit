//! Changes an agent made without its CLI reporting them, for example with a shell command: the
//! folder is looked at before and after each reply (`disk_changes.rs`), and what differs joins
//! the reply's changed files. Also keeps apart what the user or another chat wrote meanwhile.
use super::{ChangeRow, Workbench};
use crate::bridge;
use crate::disk_changes::{Baseline, Found, Kind, Reported, Scan, Seen, State, Undo, Unseen};
use gpui_kit::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a folder that took too long is left alone.
const SLOW_AGAIN: Duration = Duration::from_secs(10 * 60);

/// Folders that took too long to look through, and when that was.
pub(crate) type SlowFolders = HashMap<PathBuf, Instant>;

/// What is known about a change that was found on the disk.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundRow {
    pub kind: Kind,
    /// The CLI reported a part of it.
    pub reported: bool,
    /// Somebody else changed files in the folder during the reply.
    pub unsure: bool,
    pub before: Option<Arc<Vec<u8>>>,
    pub exec: bool,
    pub seen: Option<Seen>,
    pub note: Option<String>,
}

impl FoundRow {
    /// The content from before is only stored for a deleted text file.
    pub(super) fn to_json(&self) -> Value {
        let before = self.before.as_ref().filter(|_| self.kind == Kind::Deleted);
        json!({
            "kind": match self.kind {
                Kind::New => "new",
                Kind::Edited => "edited",
                Kind::Deleted => "deleted",
            },
            "reported": self.reported,
            "unsure": self.unsure,
            "before": before.and_then(|b| std::str::from_utf8(b).ok()),
            "exec": self.exec,
            "seen": self.seen.map(Seen::to_json),
            "note": self.note,
        })
    }

    pub(super) fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            kind: match v["kind"].as_str()? {
                "new" => Kind::New,
                "deleted" => Kind::Deleted,
                _ => Kind::Edited,
            },
            reported: v["reported"].as_bool()?,
            // In doubt, say so.
            unsure: v["unsure"].as_bool().unwrap_or(true),
            before: v["before"].as_str().map(|t| Arc::new(t.into())),
            exec: v["exec"].as_bool().unwrap_or(false),
            seen: Seen::from_json(&v["seen"]),
            note: v["note"].as_str().map(str::to_owned),
        })
    }

    /// The word beside the file, and what its tooltip says (tooltips do not wrap by themselves).
    pub(super) fn label(&self) -> (&'static str, &'static str) {
        if self.unsure {
            (
                "maybe not the agent",
                "The agent's CLI did not report this. Another chat worked in this folder during\n\
                 the reply, or you moved files or used Source Control, so it may not be this\n\
                 agent's change.",
            )
        } else if self.reported {
            (
                "partly reported",
                "What the agent's CLI reported is not all that changed in this file, so it is\n\
                 compared with what it held before the reply. The rest was most likely changed\n\
                 by a command.",
            )
        } else {
            (
                "not reported",
                "The agent's CLI did not report this. The file changed while the agent replied,\n\
                 most likely by a command it ran. A change made by you or another program\n\
                 outside Sennit looks the same.",
            )
        }
    }
}

/// The folder of a running reply.
pub(crate) struct Watch {
    folder: PathBuf,
    /// Tells this reply from the chat's next one.
    turn: Arc<()>,
    /// `None` until the folder was looked at.
    pub(super) base: Option<Arc<Result<Baseline, Unseen>>>,
    /// Files the user or another chat wrote meanwhile: how many writes there were before, and
    /// what they left (`None` until it is read).
    pub(super) others: HashMap<PathBuf, (u64, Option<State>)>,
    /// The parts and the lines of rows that were there when the reply began.
    pub(super) kept: HashMap<PathBuf, (usize, usize)>,
    /// The agent used a tool that can change files.
    pub(super) worked: bool,
    /// The newest message of the chat when the reply began.
    pub(super) after_message: i64,
    /// `file_versions.rs` has taken note of the reply.
    pub(super) recorded: bool,
    pub(super) unsure: bool,
    /// Counts what makes a comparison under way outdated.
    changes: u64,
}

/// What `take_baseline` needs.
pub(super) struct Look {
    folder: PathBuf,
    scratch: PathBuf,
    turn: Arc<()>,
}

fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

impl Workbench {
    fn watch_scratch(&self) -> PathBuf {
        self.root.join("watch")
    }

    /// A reply of the chat is about to start in `folder`. Returns what to look at first.
    pub(super) fn begin_watch(&mut self, chat_id: i64, folder: &Path) -> Option<Look> {
        self.watches.remove(&chat_id);
        // Without a project the agent works in a folder of the app.
        if folder == self.root.join("scratch") {
            return None;
        }
        let on_server = self.current_mount().is_some_and(|m| m.path == folder)
            || folder.starts_with(self.root.join("server-chats"));
        self.slow_folders.retain(|_, t| t.elapsed() < SLOW_AGAIN);
        let skip = if on_server {
            Some(Unseen::Remote)
        } else {
            let slow = self.slow_folders.contains_key(folder);
            slow.then_some(Unseen::TooSlow)
        };
        let look = skip.is_none();
        let rows = self.changes.get(&chat_id).map_or(&[][..], |r| r);
        let kept = rows
            .iter()
            .map(|r| (r.path.clone(), (r.hunks.len(), r.diff.len())));
        let turn = Arc::new(());
        let watch = Watch {
            folder: folder.to_path_buf(),
            turn: turn.clone(),
            base: skip.map(|u| Arc::new(Err(u))),
            others: HashMap::new(),
            kept: kept.collect(),
            worked: false,
            after_message: self.db.newest_message_id(chat_id).unwrap_or(0),
            recorded: false,
            // Something that chat started may still be writing.
            unsure: self
                .watches
                .values()
                .any(|w| w.worked && overlap(&w.folder, folder)),
            changes: 0,
        };
        self.watches.insert(chat_id, watch);
        look.then(|| Look {
            folder: folder.to_path_buf(),
            scratch: self.watch_scratch(),
            turn,
        })
    }

    fn watch(&mut self, chat_id: i64, turn: &Arc<()>) -> Option<&mut Watch> {
        let w = self.watches.get_mut(&chat_id)?;
        Arc::ptr_eq(&w.turn, turn).then_some(w)
    }

    /// Looks at the folder before the CLI starts.
    pub(super) async fn take_baseline(
        this: &WeakEntity<Self>,
        chat_id: i64,
        look: Look,
        cx: &mut AsyncWindowContext,
    ) {
        let (folder, scratch) = (look.folder.clone(), look.scratch);
        let base = bridge::run(async move {
            tokio::task::spawn_blocking(move || Baseline::take(&folder, &scratch))
                .await
                .unwrap_or_else(|e| Err(Unseen::Failed(e.to_string())))
        })
        .await
        .unwrap_or_else(|e| Err(Unseen::Failed(e)));
        this.update(cx, |this, _| {
            if matches!(base, Err(Unseen::TooSlow)) {
                this.slow_folders.insert(look.folder, Instant::now());
            }
            if let Some(w) = this.watch(chat_id, &look.turn) {
                w.base = Some(Arc::new(base));
            }
        })
        .ok();
    }

    /// The agent of the chat, or a subagent, uses a tool.
    pub(super) fn tool_used(&mut self, chat_id: i64, tool: &str) {
        if agents::only_reads(tool) {
            return;
        }
        let Some(w) = self.watches.get_mut(&chat_id) else {
            return;
        };
        w.worked = true;
        let folder = w.folder.clone();
        for (id, w) in &mut self.watches {
            if *id != chat_id && overlap(&w.folder, &folder) {
                w.unsure = true;
            }
        }
    }

    /// Whether the chat's list had this file already when the reply began.
    pub(super) fn changed_before(&self, chat_id: i64, path: &Path) -> bool {
        self.watches
            .get(&chat_id)
            .is_some_and(|w| w.kept.contains_key(path))
    }

    /// The chat's list of changed files changed.
    pub(super) fn changes_touched(&mut self, chat_id: i64) {
        if let Some(w) = self.watches.get_mut(&chat_id) {
            w.changes += 1;
        }
    }

    /// The user, or the chat `by`, just wrote this file: it is not the other running agents'.
    pub(super) fn wrote_file(&mut self, path: &Path, by: Option<i64>, cx: &mut Context<Self>) {
        self.proof_file_written(path, by, cx);
        self.pane_file_written(path, by);
        let mut waiting = Vec::new();
        for (id, w) in &mut self.watches {
            if Some(*id) == by || !path.starts_with(&w.folder) {
                continue;
            }
            w.changes += 1;
            let seen = w.others.entry(path.to_path_buf()).or_default();
            *seen = (seen.0 + 1, None);
            waiting.push((*id, w.turn.clone(), seen.0));
        }
        if waiting.is_empty() {
            return;
        }
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let state = cx.background_spawn(async move { State::read(&p) }).await;
            this.update(cx, |this, _| {
                for (id, turn, write) in waiting {
                    let Some(w) = this.watch(id, &turn) else {
                        continue;
                    };
                    if let Some(seen) = w.others.get_mut(&path).filter(|s| s.0 == write) {
                        seen.1 = Some(state.clone());
                        w.changes += 1;
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// The user moved, removed or reset files, and it is not known which.
    pub(super) fn files_moved(&mut self) {
        for w in self.watches.values_mut() {
            w.unsure = true;
        }
    }

    /// Compares the folder with how it was before the chat's reply. `last`: the run is over, and
    /// this is the last look, `after` some time for what is just being stopped.
    pub(super) fn find_changes(
        &mut self,
        chat_id: i64,
        last: bool,
        after: Duration,
        cx: &mut Context<Self>,
    ) {
        let Some(w) = self.watches.get(&chat_id) else {
            return;
        };
        let turn = w.turn.clone();
        let base = match w.base.as_deref() {
            Some(Ok(_)) if w.worked => w.base.clone(),
            Some(Err(why)) if w.worked => {
                let note = format!(
                    "Changes made by commands are not listed here: {}.",
                    why.text()
                );
                self.change_notes.insert(chat_id, vec![note]);
                None
            }
            _ => None,
        };
        let Some(base) = base else {
            if last {
                self.watches.remove(&chat_id);
            }
            return;
        };
        let scratch = self.watch_scratch();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            // Edits that come in during the look make it outdated.
            for _ in 0..4 {
                let input = this.update(cx, |this, _| this.scan_input(chat_id, &turn));
                let Ok(Some((reported, others, changes))) = input else {
                    return;
                };
                let (base, scratch) = (base.clone(), scratch.clone());
                let scan = bridge::run(async move {
                    let scan = move || match base.as_ref() {
                        Ok(b) => b.scan(&reported, &others, &scratch),
                        Err(e) => Err(e.clone()),
                    };
                    tokio::task::spawn_blocking(scan)
                        .await
                        .unwrap_or_else(|e| Err(Unseen::Failed(e.to_string())))
                })
                .await
                .unwrap_or_else(|e| Err(Unseen::Failed(e)));
                let done = this.update(cx, |this, cx| {
                    let Some(w) = this.watch(chat_id, &turn) else {
                        return true;
                    };
                    if w.changes != changes {
                        return false;
                    }
                    this.take_scan(chat_id, scan, cx);
                    true
                });
                if done.unwrap_or(true) {
                    break;
                }
            }
            this.update(cx, |this, _| {
                if last && this.watch(chat_id, &turn).is_some() {
                    this.watches.remove(&chat_id);
                }
            })
            .ok();
        })
        .detach();
    }

    #[allow(clippy::type_complexity)]
    fn scan_input(
        &mut self,
        chat_id: i64,
        turn: &Arc<()>,
    ) -> Option<(Vec<Reported>, HashMap<PathBuf, Option<State>>, u64)> {
        let w = self.watch(chat_id, turn)?;
        let others = w.others.iter().map(|(p, s)| (p.clone(), s.1.clone()));
        let (others, changes, kept) = (others.collect(), w.changes, w.kept.clone());
        let rows = self.changes.get(&chat_id).map_or(&[][..], |r| r);
        Some((reported(rows, &kept), others, changes))
    }

    fn take_scan(&mut self, chat_id: i64, scan: Result<Scan, Unseen>, cx: &mut Context<Self>) {
        let Some(w) = self.watches.get_mut(&chat_id) else {
            return;
        };
        w.changes += 1;
        let (kept, unsure) = (w.kept.clone(), w.unsure);
        let folder = w.folder.clone();
        let notes = match &scan {
            Ok(scan) => notes(scan, &folder),
            Err(why) => vec![format!(
                "Changes made by commands are not listed here: {}.",
                why.text()
            )],
        };
        self.change_notes.insert(chat_id, notes);
        let news = |s: &Scan| !s.found.is_empty() || !s.undone.is_empty();
        if let Some(scan) = scan.ok().filter(news) {
            let rows = self.changes.entry(chat_id).or_default();
            merge(rows, &kept, scan, unsure);
            self.keep_all_changes(chat_id);
        }
        if self.current == Some(chat_id) && self.near_bottom() {
            self.follow_chat_end(cx);
        }
        cx.notify();
    }

    /// The list of files is about to grow over the end of the chat, which was in view.
    fn follow_chat_end(&self, cx: &mut Context<Self>) {
        let scroll = self.chat_scroll.clone();
        cx.spawn(async move |this, cx| {
            // As `scroll_chat_to_end`: the height is only right after the next layout.
            for _ in 0..2 {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let shown = this.update(cx, |_, cx| {
                    scroll.scroll_to_bottom();
                    cx.notify();
                });
                if shown.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Puts back a file whose change was found on the disk.
    pub(super) fn revert_found(&mut self, chat_id: i64, row: usize, cx: &mut Context<Self>) {
        let Some((c, f)) = self
            .changes
            .get(&chat_id)
            .and_then(|r| r.get(row))
            .and_then(|c| Some((c, c.found.as_ref()?)))
        else {
            return;
        };
        let path = c.path.clone();
        // What another chat did to the file must stay: only this one's parts go then.
        let whole = f.kind == Kind::Deleted
            || !super::chat::changed_elsewhere(&self.changes, chat_id, &path);
        let undo = Undo {
            path: path.clone(),
            kind: f.kind,
            before: f.before.clone().filter(|_| whole),
            exec: f.exec,
            seen: f.seen.filter(|_| whole),
            parts: c
                .hunks
                .iter()
                .filter(|(_, undone)| !undone)
                .map(|(h, _)| h.clone())
                .collect(),
        };
        cx.spawn(async move |this, cx| {
            let res = bridge::run(undo.run()).await.and_then(|r| r);
            this.update(cx, |this, cx| {
                match res {
                    Ok(()) => this.change_reverted(chat_id, &path, cx),
                    Err(e) => {
                        this.editor_notice =
                            format!("Could not revert {}: {e}", super::files::file_name(&path))
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A changed file was put back as a whole.
    pub(super) fn change_reverted(&mut self, chat_id: i64, path: &Path, cx: &mut Context<Self>) {
        let rows = self.changes.get_mut(&chat_id);
        if let Some(c) = rows.and_then(|r| r.iter_mut().find(|c| c.path == path)) {
            c.reverted = true;
            c.show_diff = Some(false);
        }
        self.changes_touched(chat_id);
        self.wrote_file(path, Some(chat_id), cx);
        self.keep_change(chat_id, path);
        self.proof_outdated(chat_id);
        self.editor_notice.clear();
    }
}

/// What this reply is known to have done so far, without what was undone.
fn reported(rows: &[ChangeRow], kept: &HashMap<PathBuf, (usize, usize)>) -> Vec<Reported> {
    rows.iter()
        .map(|r| {
            let before = kept.get(&r.path).map_or(0, |k| k.0);
            let now = r.hunks.iter().skip(before).filter(|(_, undone)| !undone);
            Reported {
                path: r.path.clone(),
                hunks: if r.reverted {
                    Vec::new()
                } else {
                    now.map(|(h, _)| h.clone()).collect()
                },
                created: r.created && !kept.contains_key(&r.path),
            }
        })
        .collect()
}

fn notes(scan: &Scan, folder: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if !scan.shared.is_empty() {
        let names = scan.shared.iter().take(3).map(|p| {
            let rel = p.strip_prefix(folder).unwrap_or(p);
            rel.display().to_string()
        });
        let mut names = names.collect::<Vec<_>>().join(", ");
        if scan.shared.len() > 3 {
            names.push_str(&format!(" and {} more", scan.shared.len() - 3));
        }
        out.push(format!(
            "You or another chat also wrote {names} during the reply. What a command \
             changed there before that is not listed."
        ));
    }
    if scan.more > 0 {
        out.push(format!("{} more files changed.", scan.more));
    }
    out
}

/// Joins what was found with the rows. `kept`: how much of a row is from before this reply.
fn merge(
    rows: &mut Vec<ChangeRow>,
    kept: &HashMap<PathBuf, (usize, usize)>,
    scan: Scan,
    unsure: bool,
) {
    for path in &scan.undone {
        let Some(i) = rows.iter().position(|r| r.path == *path && !r.reverted) else {
            continue;
        };
        match kept.get(path) {
            Some((hunks, lines)) => {
                rows[i].hunks.truncate(*hunks);
                rows[i].diff.truncate(*lines);
            }
            None => {
                rows.remove(i);
            }
        }
    }
    for f in scan.found {
        let Found {
            path,
            kind,
            reported,
            hunks,
            before,
            exec,
            seen,
            note,
        } = f;
        let hunks: Vec<_> = if kind == Kind::New {
            let hunks = hunks.into_iter();
            hunks
                .flat_map(|h| crate::proof::pieces_of_new(&path, h))
                .collect()
        } else {
            hunks
        };
        let at = rows.iter().position(|r| r.path == path);
        let mut found = FoundRow {
            kind,
            // A row that was itself found is not a report.
            reported: reported
                && at.is_some_and(|i| rows[i].found.as_ref().is_none_or(|f| f.reported)),
            unsure,
            before,
            exec,
            seen,
            note,
        };
        let diff = hunks.iter().flat_map(|h| h.lines.iter().cloned());
        let Some(i) = at else {
            rows.push(ChangeRow {
                path,
                original: None,
                created: kind == Kind::New,
                diff: diff.collect(),
                hunks: hunks.into_iter().map(|h| (h, false)).collect(),
                show_diff: None,
                reverted: false,
                restored: false,
                found: Some(found),
            });
            continue;
        };
        let row = &mut rows[i];
        let earlier = kept.get(&path).filter(|_| !row.reverted);
        if earlier.is_some() && kind == Kind::Deleted && row.created {
            // Made in one reply and gone in the next.
            rows.remove(i);
            continue;
        }
        let from = match earlier {
            // On top of the earlier reply's change, which the user may have worked on since: the
            // file as a whole cannot be put back, only its parts.
            Some(from) if kind == Kind::Edited => {
                found.before = None;
                if row.created {
                    found.kind = Kind::New;
                    // Not as this reply found it.
                    found.seen = None;
                }
                *from
            }
            _ => {
                row.created = kind == Kind::New;
                (0, 0)
            }
        };
        row.diff.truncate(from.1);
        row.diff.extend(diff);
        row.hunks.truncate(from.0);
        row.hunks.extend(hunks.into_iter().map(|h| (h, false)));
        row.original = None;
        row.reverted = false;
        row.found = Some(found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agents::Hunk;

    fn hunk(line: &str) -> Hunk {
        Hunk {
            lines: vec![line.into()],
        }
    }

    fn row(path: &str, lines: &[&str]) -> ChangeRow {
        ChangeRow {
            path: path.into(),
            original: Some("old".into()),
            created: false,
            diff: lines.iter().map(|l| l.to_string()).collect(),
            hunks: lines.iter().map(|l| (hunk(l), false)).collect(),
            show_diff: Some(true),
            reverted: false,
            restored: false,
            found: None,
        }
    }

    fn found(path: &str, kind: Kind, line: &str) -> Found {
        Found {
            path: path.into(),
            kind,
            reported: true,
            hunks: vec![hunk(line)],
            before: Some(Arc::new(b"before".to_vec())),
            exec: false,
            seen: None,
            note: None,
        }
    }

    #[core::prelude::v1::test]
    fn a_found_change_takes_the_place_of_what_was_reported() {
        let mut rows = vec![row("/a", &["+1"]), row("/b", &["+2"]), row("/c", &["+3"])];
        rows[2].reverted = true;
        let scan = Scan {
            found: vec![
                found("/a", Kind::Edited, "+all"),
                found("/d", Kind::New, "+n"),
            ],
            undone: vec!["/b".into(), "/c".into()],
            ..Scan::default()
        };
        merge(&mut rows, &HashMap::new(), scan, true);
        let paths: Vec<_> = rows.iter().map(|r| r.path.as_path()).collect();
        assert_eq!(
            paths,
            ["/a", "/c", "/d"].map(Path::new),
            "one the user undid stays as undone"
        );
        assert_eq!(rows[0].diff, ["+all"]);
        assert_eq!(rows[0].original, None);
        assert_eq!(rows[0].show_diff, Some(true));
        let f = rows[0].found.as_ref().unwrap();
        assert!(f.reported && f.unsure && f.before.is_some());
        assert!(rows[2].created);

        // Looked at again later in the same run: still not a report.
        let again = Scan {
            found: vec![found("/d", Kind::New, "+m")],
            ..Scan::default()
        };
        assert_eq!(reported(&rows, &HashMap::new())[2].hunks, [hunk("+n")]);
        merge(&mut rows, &HashMap::new(), again, false);
        assert_eq!(rows[2].diff, ["+m"]);
        assert!(!rows[2].found.as_ref().unwrap().reported);
    }

    #[core::prelude::v1::test]
    fn changes_of_an_earlier_reply_stay_when_it_goes_on() {
        // "Prove it" keeps the rows while the agent writes a test.
        let mut rows = vec![row("/a", &["+1", "+2"]), row("/b", &["+3"])];
        let kept: HashMap<PathBuf, (usize, usize)> =
            HashMap::from([("/a".into(), (1, 1)), ("/b".into(), (1, 1))]);
        assert_eq!(reported(&rows, &kept)[0].hunks, [hunk("+2")]);
        let scan = Scan {
            found: vec![found("/a", Kind::Edited, "+cmd")],
            undone: vec!["/b".into()],
            ..Scan::default()
        };
        merge(&mut rows, &kept, scan, false);
        assert_eq!(rows[0].diff, ["+1", "+cmd"]);
        // The user may have edited it in between.
        assert_eq!(rows[0].found.as_ref().unwrap().before, None);
        assert_eq!(rows[1].diff, ["+3"]);
    }

    #[core::prelude::v1::test]
    fn found_rows_survive_being_stored() {
        let dir = std::env::temp_dir().join(format!("sennit-test-found-{}", std::process::id()));
        std::fs::write(&dir, "x").unwrap();
        let State::File { seen, .. } = State::read(&dir) else {
            panic!("a file");
        };
        std::fs::remove_file(&dir).unwrap();
        let mut f = FoundRow {
            kind: Kind::Deleted,
            reported: false,
            unsure: true,
            before: Some(Arc::new(b"text\r\n".to_vec())),
            exec: true,
            seen,
            note: Some("n".into()),
        };
        assert_eq!(FoundRow::from_json(&f.to_json()), Some(f.clone()));
        // Only a deleted file needs its content: others may have been edited since.
        f.kind = Kind::Edited;
        let back = FoundRow::from_json(&f.to_json()).unwrap();
        assert_eq!((back.before, back.seen), (None, f.seen));
        assert_eq!(FoundRow::from_json(&Value::Null), None);
    }
}
