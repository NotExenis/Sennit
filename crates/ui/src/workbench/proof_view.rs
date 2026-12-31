//! Proof view in the "Agent changed N files" panel: starting and stopping the check of each
//! part (`proof.rs`), the marks, and what to do with the parts nothing notices.

use super::{ChangeRow, Workbench};
use crate::attempts;
use crate::proof::{self, Job, Mark, Part};
use crate::shape::Corners as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::SystemTime;

pub(crate) struct Proofs {
    chats: HashMap<i64, Proof>,
    check: Entity<InputState>,
    /// The chat whose panel asks for the check command.
    asking: Option<i64>,
}

struct Proof {
    folder: PathBuf,
    command: String,
    items: Vec<Item>,
    /// Set while a check runs; setting the flag ends it.
    stop: Option<Arc<AtomicBool>>,
    error: Option<String>,
    /// Which of the undecided loose parts the card shows.
    at: usize,
    /// What happened to the project since the marks were made.
    outdated: Option<Outdated>,
    /// The files with parts, as they were last seen.
    seen: HashMap<PathBuf, Seen>,
    /// Tells this check from a later one of the chat.
    id: Arc<()>,
    /// The part the agent is writing a test for, and whether its turn has begun.
    proving: Option<(Part, bool)>,
}

struct Item {
    part: Part,
    mark: Mark,
    /// The user said it is fine as it is.
    fine: bool,
    /// The agent was asked for a test already.
    tried: bool,
    /// Its place in the file was edited since it was judged.
    edited: bool,
}

impl Item {
    fn mark(&self) -> &Mark {
        static EDITED: LazyLock<Mark> =
            LazyLock::new(|| Mark::Unknown("It was edited since the check.".into()));
        match &self.mark {
            m @ (Mark::Waiting | Mark::Checking) => m,
            _ if self.edited => &EDITED,
            m => m,
        }
    }
}

/// Why marks may not hold any more.
#[derive(Debug, Clone, PartialEq)]
enum Outdated {
    TakenOut,
    /// This file was edited, by the user, another chat or another program.
    Edited(String),
    Moved,
}

impl Outdated {
    fn text(&self) -> String {
        match self {
            Self::TakenOut => "Something was taken out since this was checked. Check again \
                               before taking out more."
                .into(),
            Self::Edited(name) => format!(
                "{name} was edited since this was checked, so the marks may not hold any more."
            ),
            Self::Moved => "Files were added, moved or deleted since this was checked, so the \
                            marks may not hold any more."
                .into(),
        }
    }
}

/// A file as it was last seen: when and how long, and what it held (`None`: gone).
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    meta: Option<(SystemTime, u64)>,
    content: Option<u64>,
}

/// A file to look at, with what is known of it and its parts by their index.
struct Look {
    path: PathBuf,
    before: Option<Seen>,
    parts: Vec<(usize, Option<agents::Hunk>)>,
}

/// What a look showed.
struct Looked {
    path: PathBuf,
    now: Seen,
    /// It holds something else than before, and these parts cannot be found in it any more.
    changed: Option<Vec<usize>>,
}

impl Look {
    /// `None`: as it was.
    fn look(self) -> Option<Looked> {
        let meta = std::fs::metadata(&self.path)
            .ok()
            .and_then(|m| Some((m.modified().ok()?, m.len())));
        if self.before.as_ref().is_some_and(|b| b.meta == meta) {
            return None;
        }
        let bytes = std::fs::read(&self.path).ok();
        let content = bytes.as_ref().map(|b| {
            let mut h = DefaultHasher::new();
            b.hash(&mut h);
            h.finish()
        });
        let changed = self.before.is_some_and(|b| b.content != content);
        let text = bytes.and_then(|b| String::from_utf8(b).ok());
        let gone = |h: &Option<agents::Hunk>| match (h, &text) {
            (Some(h), Some(t)) => h.revert_in(t).is_err(),
            _ => true,
        };
        let edited = self.parts.iter().filter(|(_, h)| gone(h));
        Some(Looked {
            changed: changed.then(|| edited.map(|(i, _)| *i).collect()),
            path: self.path,
            now: Seen { meta, content },
        })
    }
}

impl Drop for Proof {
    fn drop(&mut self) {
        self.halt();
    }
}

impl Proof {
    fn looked(&mut self, looked: Vec<Looked>) {
        for l in looked {
            // Two looks can overlap: only the first one tells what changed.
            let known = self.seen.insert(l.path.clone(), l.now.clone());
            let Some(edited) = l.changed.filter(|_| known.as_ref() != Some(&l.now)) else {
                continue;
            };
            for i in edited {
                self.items[i].edited = true;
            }
            let rel = l.path.strip_prefix(&self.folder).unwrap_or(&l.path);
            let name = rel.display().to_string();
            self.outdated.get_or_insert(Outdated::Edited(name));
        }
    }

    fn halt(&mut self) {
        if let Some(s) = self.stop.take() {
            s.store(true, Ordering::Relaxed);
        }
        for i in &mut self.items {
            if matches!(i.mark, Mark::Waiting | Mark::Checking) {
                i.mark = Mark::Unknown("The check ended before this was judged.".into());
            }
        }
    }
}

impl Proofs {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let check = cx.new(|cx| {
            InputState::new(window, cx).placeholder("For example cargo test or npm test")
        });
        cx.subscribe_in(&check, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.start_proof(window, cx);
            }
        })
        .detach();
        Self {
            chats: HashMap::new(),
            check,
            asking: None,
        }
    }

    pub(crate) fn forget(&mut self, chat_id: i64) {
        self.chats.remove(&chat_id);
        if self.asking == Some(chat_id) {
            self.asking = None;
        }
    }

    /// The user stopped the reply, so no test is coming.
    pub(crate) fn turn_stopped(&mut self, chat_id: i64) {
        if let Some(p) = self.chats.get_mut(&chat_id) {
            p.proving = None;
        }
    }

    /// A turn of the chat begins. True if it is the one that writes a test for a loose part:
    /// the changes and their marks stay then. Otherwise they are forgotten.
    pub(crate) fn turn_starts(&mut self, chat_id: i64) -> bool {
        let proving = self
            .chats
            .get_mut(&chat_id)
            .and_then(|p| p.proving.as_mut());
        match proving {
            Some((_, begun)) if !*begun => {
                *begun = true;
                true
            }
            _ => {
                self.forget(chat_id);
                false
            }
        }
    }
}

/// What can be taken out alone. A new file counts as one part if it has no separate pieces, or
/// if it was edited in a way that does not show what its pieces are now.
fn parts_of(rows: &[ChangeRow]) -> Vec<Part> {
    rows.iter()
        .filter(|r| !r.reverted)
        .flat_map(|r| {
            let part = |hunk| Part {
                path: r.path.clone(),
                hunk,
            };
            if r.created && !(r.hunks.len() > 1 && r.hunks.iter().all(|(h, _)| proof::adds_only(h)))
            {
                vec![part(None)]
            } else if r.hunks.is_empty() && r.found.is_some() {
                // Listed as not checked.
                vec![part(Some(agents::Hunk { lines: Vec::new() }))]
            } else {
                let kept = r.hunks.iter().filter(|(_, undone)| !undone);
                kept.map(|(h, _)| part(Some(h.clone()))).collect()
            }
        })
        .collect()
}

/// Where a part is in the panel: its row, and its hunk unless it is a whole file. `None` once
/// it was undone.
fn place_of(rows: &[ChangeRow], part: &Part) -> Option<(usize, Option<usize>)> {
    let row = rows
        .iter()
        .position(|r| r.path == part.path && !r.reverted)?;
    match &part.hunk {
        None => Some((row, None)),
        Some(h) if h.lines.is_empty() => Some((row, None)),
        Some(h) => {
            let mut hunks = rows[row].hunks.iter();
            let i = hunks.position(|(x, undone)| !undone && x == h)?;
            Some((row, Some(i)))
        }
    }
}

/// The marks of the parts that are still in place.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Tally {
    pub(super) proven: usize,
    /// Only the build needs them, as far as the check shows.
    builds: usize,
    pub(super) loose: usize,
    pub(super) unread: usize,
    fine: usize,
    unknown: usize,
}

fn tally<'a>(rows: &[ChangeRow], items: impl Iterator<Item = &'a Item>) -> Tally {
    let in_place = items.filter(|i| place_of(rows, &i.part).is_some());
    Tally::of(in_place.map(|i| (i.mark(), i.fine)))
}

impl Tally {
    /// Counts marks, each with whether the user said the part is fine as it is.
    pub(super) fn of<'a>(marks: impl Iterator<Item = (&'a Mark, bool)>) -> Self {
        let mut t = Self::default();
        for (mark, fine) in marks {
            match mark {
                Mark::Proven(_) => t.proven += 1,
                Mark::Builds(_) => t.builds += 1,
                Mark::Loose | Mark::Unread if fine => t.fine += 1,
                Mark::Loose => t.loose += 1,
                Mark::Unread => t.unread += 1,
                Mark::Unknown(_) => t.unknown += 1,
                Mark::Waiting | Mark::Checking => {}
            }
        }
        t
    }

    /// The counts after the first two, those that are not zero.
    fn others(&self) -> Vec<String> {
        [
            (self.builds, "build only"),
            (self.unread, "not read"),
            (self.fine, "fine"),
            (self.unknown, "not checked"),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect()
    }
}

fn summary(t: &Tally) -> String {
    let mut out = vec![format!("{} proven", t.proven), format!("{} loose", t.loose)];
    out.extend(t.others());
    out.join(" · ")
}

/// For comparing attempts: how many of the parts that could be judged are proven, and what the
/// others are.
pub(super) fn score(t: &Tally) -> (String, String) {
    let judged = t.proven + t.builds + t.loose + t.unread + t.fine;
    let text = match judged {
        0 => "No change could be judged".to_string(),
        1 => format!("{} of 1 change proven", t.proven),
        n => format!("{} of {n} changes proven", t.proven),
    };
    let loose = (t.loose > 0).then(|| format!("{} loose", t.loose));
    let rest: Vec<String> = loose.into_iter().chain(t.others()).collect();
    (text, rest.join(" · "))
}

impl Workbench {
    fn proof_folder(&self, chat_id: i64) -> Option<PathBuf> {
        if self.remote.is_some() || self.server_of(Some(chat_id)).is_some() {
            return None;
        }
        self.attempt_dir_for(chat_id)
            .or_else(|| self.other_folder_of(chat_id))
            .or_else(|| self.workspace.clone())
    }

    /// The panel is about to grow: keeps the last message in view if it was.
    fn keep_chat_end(&self, window: &mut Window) {
        if self.near_bottom() {
            self.scroll_chat_to_end(window);
        }
    }

    /// Shows the check command to use, filled in with the last one or a guess.
    fn ask_proof(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat_id) = self.current else { return };
        let Some(folder) = self.proof_folder(chat_id) else {
            return;
        };
        let last = self.db.get_setting(&check_key(&folder)).ok().flatten();
        self.proofs.asking = Some(chat_id);
        self.keep_chat_end(window);
        cx.spawn_in(window, async move |this, cx| {
            let command = match last {
                Some(c) => c,
                None => {
                    cx.background_spawn(async move { attempts::guess_check(&folder) })
                        .await
                }
            };
            this.update_in(cx, |this, window, cx| {
                let check = this.proofs.check.clone();
                check.update(cx, |s, cx| s.set_value(command, window, cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn start_proof(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat_id) = self.current.filter(|id| !self.runs.contains_key(id)) else {
            return;
        };
        let Some(folder) = self.proof_folder(chat_id) else {
            return;
        };
        let command = self.proofs.check.read(cx).value().trim().to_string();
        if command.is_empty() {
            return;
        }
        let _ = self.db.set_setting(&check_key(&folder), &command);
        let parts = parts_of(self.shown_changes());
        let all = (0..parts.len()).collect();
        self.proofs.forget(chat_id);
        self.proofs.chats.insert(
            chat_id,
            Proof {
                folder,
                command,
                items: parts
                    .into_iter()
                    .map(|part| Item {
                        part,
                        mark: Mark::Waiting,
                        fine: false,
                        tried: false,
                        edited: false,
                    })
                    .collect(),
                stop: None,
                error: None,
                at: 0,
                outdated: None,
                seen: HashMap::new(),
                id: Arc::new(()),
                proving: None,
            },
        );
        self.poll_proof(cx);
        self.run_proof(chat_id, all, window, cx);
    }

    /// Checks the given items on a thread of its own (it can take many minutes).
    fn run_proof(
        &mut self,
        chat_id: i64,
        which: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let data = self.root.clone();
        let Some(p) = self.proofs.chats.get_mut(&chat_id) else {
            return;
        };
        p.halt();
        p.error = None;
        let stop = Arc::new(AtomicBool::new(false));
        p.stop = Some(stop.clone());
        for &i in &which {
            p.items[i].mark = Mark::Waiting;
            p.items[i].edited = false;
        }
        let job = Job {
            data,
            folder: p.folder.clone(),
            command: p.command.clone(),
            parts: which.iter().map(|&i| p.items[i].part.clone()).collect(),
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let flag = stop.clone();
        std::thread::spawn(move || {
            let r = proof::run(&job, &flag, |i, m| {
                let _ = tx.send(Ok((i, m)));
            });
            if let Err(e) = r {
                let _ = tx.send(Err(e));
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let step = rx.recv().await;
                let done = step.is_none();
                let going = this.update_in(cx, |this, window, cx| {
                    // Another check may have taken its place.
                    let Some(p) = this
                        .proofs
                        .chats
                        .get_mut(&chat_id)
                        .filter(|p| p.stop.as_ref().is_some_and(|s| Arc::ptr_eq(s, &stop)))
                    else {
                        return false;
                    };
                    match step {
                        Some(Ok((i, mark))) => p.items[which[i]].mark = mark,
                        Some(Err(e)) => p.error = Some(e),
                        None => p.halt(),
                    }
                    if done && this.current == Some(chat_id) {
                        this.keep_chat_end(window);
                    }
                    cx.notify();
                    !done
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// The turn that was to write a test ended: check that part again.
    pub(crate) fn proof_turn_ended(
        &mut self,
        chat_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.runs.contains_key(&chat_id) {
            return;
        }
        let Some(p) = self.proofs.chats.get_mut(&chat_id) else {
            return;
        };
        if !p.proving.as_ref().is_some_and(|(_, begun)| *begun) {
            return;
        }
        let part = p.proving.take().map(|(part, _)| part);
        if let Some(i) = p.items.iter().position(|i| Some(&i.part) == part.as_ref()) {
            p.items[i].tried = true;
            self.run_proof(chat_id, vec![i], window, cx);
        }
    }

    fn prove(&mut self, item: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat_id) = self.current else { return };
        let allow_edits = self.allow_edits;
        let reads = self.mode_of(Some(chat_id)).only_reads();
        let Some(p) = self.proofs.chats.get_mut(&chat_id) else {
            return;
        };
        if !allow_edits {
            p.error = Some("Turn on “Agent edits” first: the agent has to write a test.".into());
            cx.notify();
            return;
        }
        if reads {
            p.error = Some("Switch this chat to Edit first: the agent has to write a test.".into());
            cx.notify();
            return;
        }
        let part = p.items[item].part.clone();
        let rel = part.path.strip_prefix(&p.folder).unwrap_or(&part.path);
        let text = proof::prove_prompt(&rel.display().to_string(), &part, &p.command);
        p.error = None;
        p.proving = Some((part, false));
        if !self.dispatch(Some(chat_id), text, &[], window, cx) {
            if let Some(p) = self.proofs.chats.get_mut(&chat_id) {
                p.proving = None;
            }
        }
        cx.notify();
    }

    fn take_out(&mut self, item: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat_id) = self.current else { return };
        let Some(p) = self.proofs.chats.get(&chat_id) else {
            return;
        };
        let place = place_of(self.shown_changes(), &p.items[item].part);
        match place {
            Some((row, Some(hunk))) => self.revert_hunk(row, hunk, window, cx),
            Some((row, None)) => self.revert_change(row, window, cx),
            None => {}
        }
    }

    /// A part was undone: the other marks were made with it in place.
    pub(crate) fn proof_outdated(&mut self, chat_id: i64) {
        if let Some(p) = self.proofs.chats.get_mut(&chat_id) {
            p.outdated = Some(Outdated::TakenOut);
        }
    }

    /// The user, or the chat `by`, wrote a file. What the chat that was checked writes itself is
    /// either a change to judge anew or the test it was asked for.
    pub(super) fn proof_file_written(
        &mut self,
        path: &std::path::Path,
        by: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        for (id, p) in &mut self.proofs.chats {
            let has_parts = p.items.iter().any(|i| i.part.path == path);
            let Ok(rel) = path.strip_prefix(&p.folder) else {
                continue;
            };
            // Whether a file with parts now holds something else is looked up.
            if Some(*id) != by && !has_parts && !proof::is_prose(rel) && p.outdated.is_none() {
                p.outdated = Some(Outdated::Edited(rel.display().to_string()));
                cx.notify();
            }
        }
        self.poll_proof(cx);
    }

    pub(super) fn proof_files_moved(&mut self) {
        for p in self.proofs.chats.values_mut() {
            p.outdated.get_or_insert(Outdated::Moved);
        }
    }

    /// Looks whether the files with marks in the chat on screen still hold what was checked: they
    /// can be edited here, in another program or by git.
    pub(super) fn poll_proof(&mut self, cx: &mut Context<Self>) {
        let Some(chat_id) = self.current else { return };
        let Some(p) = self.proofs.chats.get(&chat_id) else {
            return;
        };
        let mut looks: Vec<Look> = Vec::new();
        for (i, item) in p.items.iter().enumerate() {
            let part = (i, item.part.hunk.clone());
            match looks.iter_mut().find(|l| l.path == item.part.path) {
                Some(l) => l.parts.push(part),
                None => looks.push(Look {
                    path: item.part.path.clone(),
                    before: p.seen.get(&item.part.path).cloned(),
                    parts: vec![part],
                }),
            }
        }
        let id = p.id.clone();
        cx.spawn(async move |this, cx| {
            let looked: Vec<Looked> = cx
                .background_spawn(async move { looks.into_iter().filter_map(Look::look).collect() })
                .await;
            if looked.is_empty() {
                return;
            }
            this.update(cx, |this, cx| {
                let p = this.proofs.chats.get_mut(&chat_id);
                if let Some(p) = p.filter(|p| Arc::ptr_eq(&p.id, &id)) {
                    p.looked(looked);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The mark of a hunk, or of a whole new file, in the chat on screen.
    pub(super) fn proof_mark(&self, row: &ChangeRow, hunk: Option<&agents::Hunk>) -> Option<&Mark> {
        let p = self.proofs.chats.get(&self.current?)?;
        let item = p
            .items
            .iter()
            .find(|i| i.part.path == row.path && i.part.hunk.as_ref() == hunk)?;
        Some(item.mark())
    }

    /// What to say with marks that were made before something else changed.
    pub(super) fn proof_doubt(&self) -> Option<String> {
        let p = self.proofs.chats.get(&self.current?)?;
        p.outdated.as_ref().map(Outdated::text)
    }

    /// The dot beside a changed file: loose if any part is, proven if every judged part is, and
    /// neither if the build alone needs some.
    pub(super) fn proof_dot(&self, row: usize, theme: &Theme) -> Option<AnyElement> {
        let p = self.proofs.chats.get(&self.current?)?;
        let r = self.shown_changes().get(row).filter(|r| !r.reverted)?;
        let t = tally(std::slice::from_ref(r), p.items.iter());
        let color = match t {
            Tally { loose: 1.., .. } | Tally { unread: 1.., .. } => theme.warning,
            Tally { builds: 1.., .. } => theme.muted_foreground,
            Tally { proven: 1.., .. } => theme.success,
            _ => return None,
        };
        let (color, tip) = match &p.outdated {
            Some(why) => (
                theme.muted_foreground,
                format!("{}\n{}", summary(&t), why.text()),
            ),
            None => (color, summary(&t)),
        };
        Some(
            div()
                .id(("proof-dot", row))
                .p_1()
                .child(crate::widgets::dot(color))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .into_any_element(),
        )
    }

    /// The short result for the panel's header.
    pub(super) fn proof_summary(&self) -> Option<String> {
        let p = self.proofs.chats.get(&self.current?)?;
        if p.stop.is_some() {
            let todo = |m: &Mark| matches!(m, Mark::Waiting | Mark::Checking);
            let left = p.items.iter().filter(|i| todo(&i.mark)).count();
            return Some(format!("Checking, {left} to go"));
        }
        (p.error.is_none()).then(|| {
            let text = summary(&tally(self.shown_changes(), p.items.iter()));
            match p.outdated {
                Some(_) => format!("{text} · outdated"),
                None => text,
            }
        })
    }

    /// The bottom of the changes panel: the way in, the progress, or the loose parts.
    pub(super) fn proof_section(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chat_id = self.current?;
        let theme = cx.theme().clone();
        let busy = self.runs.contains_key(&chat_id);
        let col = div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(theme.border)
            .text_xs();
        let muted = |t: String| {
            div()
                .flex_1()
                .min_w_0()
                .text_color(theme.muted_foreground)
                .child(t)
        };
        let line = || div().flex().items_center().gap_2();

        if self.proofs.asking == Some(chat_id) {
            return Some(
                col.child(muted(
                    "Takes out each change alone in a hidden copy of the project and runs this \
                     command, to see which changes something notices. Uses no AI."
                        .into(),
                ))
                .child(
                    line()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.proofs.check).small()),
                        )
                        .child(
                            Button::new("proof-go")
                                .small()
                                .primary()
                                .label("Check")
                                .disabled(busy)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.start_proof(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("proof-cancel")
                                .small()
                                .ghost()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _w, cx| {
                                    this.proofs.asking = None;
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
            );
        }
        let again = |label: &'static str, cx: &mut Context<Self>| {
            Button::new("proof-ask")
                .xsmall()
                .outline()
                .label(label)
                .on_click(cx.listener(|this, _, window, cx| this.ask_proof(window, cx)))
        };
        let Some(p) = self.proofs.chats.get(&chat_id) else {
            let possible = !busy
                && self.proof_folder(chat_id).is_some()
                && !parts_of(self.shown_changes()).is_empty();
            return possible.then(|| {
                col.child(
                    line()
                        .child(muted("Which of these changes matter?".into()))
                        .child(again("Proof view", cx)),
                )
                .into_any_element()
            });
        };

        if p.stop.is_some() {
            let now = p.items.iter().find(|i| i.mark == Mark::Checking);
            let text = match now {
                Some(i) => format!("Checking without a change in {}", self.proof_place(p, i)),
                None => "Running the check once with everything in place…".into(),
            };
            return Some(
                col.child(
                    line().child(muted(text)).child(
                        Button::new("proof-stop")
                            .xsmall()
                            .outline()
                            .label("Stop")
                            .on_click(cx.listener(move |this, _, _w, cx| {
                                if let Some(p) = this.proofs.chats.get_mut(&chat_id) {
                                    p.halt();
                                }
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element(),
            );
        }

        let mut col = col;
        if let Some(e) = &p.error {
            col = col.child(crate::widgets::banner(e.clone(), theme.warning).text_xs());
        }
        if p.proving.is_some() {
            let text = "The agent is writing a test. The change is checked again after it.";
            return Some(col.child(muted(text.into())).into_any_element());
        }
        let rows = self.shown_changes();
        let loose: Vec<(usize, &Item)> = p
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| matches!(i.mark(), Mark::Loose | Mark::Unread) && !i.fine)
            .filter(|(_, i)| place_of(rows, &i.part).is_some())
            .collect();
        let Some(&(item, shown)) = loose.get(p.at.min(loose.len().saturating_sub(1))) else {
            let text = match tally(rows, p.items.iter()) {
                _ if p.error.is_some() => String::new(),
                _ if p.outdated.is_some() => {
                    p.outdated.as_ref().map(Outdated::text).unwrap_or_default()
                }
                Tally {
                    proven: 0,
                    builds: 0,
                    fine: 0,
                    ..
                } => "Nothing here could be checked.".into(),
                Tally { builds: 1.., .. } => {
                    "Nothing loose is left. The project does not build without the changes marked \
                     “build only”, but no test showed that they do the right thing."
                        .into()
                }
                Tally { fine: 0, .. } => "Every change that could be checked is proven.".into(),
                _ => "Nothing loose is left to look at.".into(),
            };
            return Some(
                col.child(
                    line()
                        .child(muted(text))
                        .when(!busy, |d| d.child(again("Check again", cx))),
                )
                .into_any_element(),
            );
        };
        let at = p.at.min(loose.len() - 1);
        let total = loose.len();
        let unread = shown.mark == Mark::Unread;
        let step = |id: &'static str, icon: IconName, to: usize, cx: &mut Context<Self>| {
            Button::new(id)
                .xsmall()
                .ghost()
                .icon(icon)
                .on_click(cx.listener(move |this, _, _w, cx| {
                    if let Some(p) = this.proofs.chats.get_mut(&chat_id) {
                        p.at = to;
                    }
                    cx.notify();
                }))
        };
        col = col.child(
            line()
                .child(crate::widgets::dot(theme.warning))
                .child(div().flex_1().min_w_0().truncate().child(format!(
                    "{} {} of {total}: {}",
                    if unread { "Not read" } else { "Loose" },
                    at + 1,
                    self.proof_place(p, shown)
                )))
                .when(total > 1, |d| {
                    d.child(step(
                        "proof-prev",
                        IconName::ChevronLeft,
                        (at + total - 1) % total,
                        cx,
                    ))
                    .child(step(
                        "proof-next",
                        IconName::ChevronRight,
                        (at + 1) % total,
                        cx,
                    ))
                }),
        );
        let note = if let Some(why) = &p.outdated {
            why.text()
        } else if unread {
            "The check passes even with this whole file broken on purpose. Either no test uses it, \
             or the check reads the file in your own folder instead (linked packages do that), or \
             the command hides failures (a pipe does)."
                .into()
        } else if shown.tried {
            "The agent was asked for a test, and the check still passes without this change.".into()
        } else {
            "The check passes without this change. It may still be needed: the check just does not \
             notice."
                .into()
        };
        col = col.child(muted(note));
        if let Some(h) = &shown.part.hunk {
            let mut code = div()
                .id("proof-code")
                .max_h(px(120.))
                .overflow_y_scroll()
                .p_2()
                .corners_md()
                .bg(theme.background)
                .font_family(theme.mono_font_family.clone());
            for l in h.lines.iter().take(60) {
                let color = match l.chars().next() {
                    Some('+') => theme.success,
                    Some('-') => theme.danger,
                    _ => theme.muted_foreground,
                };
                code = code.child(div().text_color(color).child(l.clone()));
            }
            col = col.child(super::own_scroll("proof-code-wrap", code));
        }
        Some(
            col.child(
                line()
                    .flex_wrap()
                    .when(!busy, |d| {
                        d.child(
                            Button::new("proof-prove")
                                .xsmall()
                                .primary()
                                .label("Prove it")
                                .tooltip("The agent writes a test that fails without this change")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.prove(item, window, cx)
                                })),
                        )
                    })
                    // Nothing is known about a file the check does not read.
                    .when(!busy && !unread, |d| {
                        d.child(
                            Button::new("proof-out")
                                .xsmall()
                                .outline()
                                .danger()
                                .label("Take it out")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.take_out(item, window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("proof-fine")
                            .xsmall()
                            .outline()
                            .label("Fine as is")
                            .on_click(cx.listener(move |this, _, _w, cx| {
                                if let Some(p) = this.proofs.chats.get_mut(&chat_id) {
                                    p.items[item].fine = true;
                                }
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .when(!busy, |d| d.child(again("Check again", cx).ghost())),
            )
            .into_any_element(),
        )
    }

    /// For example `src/main.rs (change 2)`.
    fn proof_place(&self, p: &Proof, item: &Item) -> String {
        let path = &item.part.path;
        let rel = path.strip_prefix(&p.folder).unwrap_or(path).display();
        match place_of(self.shown_changes(), &item.part) {
            Some((row, Some(h))) if self.shown_changes()[row].hunks.len() > 1 => {
                format!("{rel} (change {})", h + 1)
            }
            Some((row, None)) if self.shown_changes()[row].created => format!("{rel} (new file)"),
            _ => rel.to_string(),
        }
    }
}

/// The word and color for a mark in the diff, and what its tooltip says.
pub(super) fn mark_label(mark: &Mark, theme: &Theme) -> Option<(&'static str, Hsla, String)> {
    match mark {
        Mark::Waiting | Mark::Checking => None,
        Mark::Proven(why) => Some((
            "proven",
            theme.success,
            format!("The check fails without it:\n{why}"),
        )),
        Mark::Builds(why) => Some((
            "build only",
            theme.muted_foreground,
            format!("The project does not build or load without it. No test failed:\n{why}"),
        )),
        Mark::Loose => Some((
            "loose",
            theme.warning,
            "The check passes without it.".into(),
        )),
        Mark::Unread => Some((
            "not read",
            theme.warning,
            "The check passes even with this whole file broken on purpose.".into(),
        )),
        Mark::Unknown(why) => Some(("not checked", theme.muted_foreground, why.clone())),
    }
}

pub(super) fn check_key(folder: &std::path::Path) -> String {
    format!("proof_check:{}", folder.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(path: &str, created: bool, hunks: &[(&str, bool)]) -> ChangeRow {
        ChangeRow {
            path: path.into(),
            original: None,
            created,
            diff: Vec::new(),
            hunks: hunks
                .iter()
                .map(|(l, undone)| {
                    let lines = vec![l.to_string()];
                    (agents::Hunk { lines }, *undone)
                })
                .collect(),
            show_diff: None,
            reverted: false,
            restored: false,
            found: None,
        }
    }

    #[core::prelude::v1::test]
    fn parts_leave_out_what_was_undone_and_a_new_file_with_other_edits_is_one_part() {
        let mut gone = row("gone", false, &[("+x", false)]);
        gone.reverted = true;
        let rows = [
            row("a", false, &[("+1", true), ("+2", false)]),
            row("new", true, &[("+1", false), ("-1", false)]),
            gone,
        ];
        let parts = parts_of(&rows);
        assert_eq!(parts.len(), 2);
        assert_eq!(place_of(&rows, &parts[0]), Some((0, Some(1))));
        assert_eq!(place_of(&rows, &parts[1]), Some((1, None)));

        let undone = [row("a", false, &[("+1", true), ("+2", true)])];
        assert_eq!(place_of(&undone, &parts[0]), None);
    }

    #[core::prelude::v1::test]
    fn the_pieces_of_a_new_file_are_parts_unless_it_was_edited_otherwise() {
        let mut rows = [row(
            "new",
            true,
            &[("+1", false), ("+2", true), ("+3", false)],
        )];
        let parts = parts_of(&rows);
        assert_eq!(parts.len(), 2);
        assert_eq!(place_of(&rows, &parts[1]), Some((0, Some(2))));

        rows[0].hunks[0].0.lines = vec!["-0".into(), "+1".into()];
        let parts = parts_of(&rows);
        assert!(matches!(&parts[..], [Part { hunk: None, .. }]));
        let one = [row("new", true, &[("+1", false)])];
        assert!(matches!(&parts_of(&one)[..], [Part { hunk: None, .. }]));
    }

    #[core::prelude::v1::test]
    fn an_edit_outdates_the_marks_and_drops_that_of_its_own_place() {
        let dir = std::env::temp_dir().join(format!("sennit-test-outdated-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.py");
        let write = |text: &str| std::fs::write(&path, text).unwrap();
        write("one\nmid\ntwo\n");
        let item = |line: &str, mark| Item {
            part: Part {
                path: path.clone(),
                hunk: Some(agents::Hunk {
                    lines: vec![line.into()],
                }),
            },
            mark,
            fine: false,
            tried: false,
            edited: false,
        };
        let mut p = Proof {
            folder: dir.clone(),
            command: String::new(),
            items: vec![
                item("+one", Mark::Loose),
                item("+two", Mark::Proven(String::new())),
            ],
            stop: None,
            error: None,
            at: 0,
            outdated: None,
            seen: HashMap::new(),
            id: Arc::new(()),
            proving: None,
        };
        let look = |p: &Proof| {
            Look {
                path: path.clone(),
                before: p.seen.get(&path).cloned(),
                parts: vec![
                    (0, p.items[0].part.hunk.clone()),
                    (1, p.items[1].part.hunk.clone()),
                ],
            }
            .look()
        };
        let first = look(&p);
        p.looked(first.into_iter().collect());
        assert_eq!(p.outdated, None, "the first look only takes note");
        assert!(look(&p).is_none());

        // Written again with the same content, as by a formatter with nothing to do.
        p.seen.get_mut(&path).unwrap().meta = None;
        let same = look(&p);
        p.looked(same.into_iter().collect());
        assert_eq!(p.outdated, None);

        write("one\nmid\ntwo and more\n");
        let edited = look(&p);
        p.looked(edited.into_iter().collect());
        assert_eq!(p.outdated, Some(Outdated::Edited("a.py".into())));
        assert_eq!(p.items[0].mark(), &Mark::Loose);
        assert!(matches!(p.items[1].mark(), Mark::Unknown(_)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[core::prelude::v1::test]
    fn the_tally_leaves_out_what_was_undone() {
        let rows = [row(
            "a",
            false,
            &[
                ("+1", false),
                ("+2", true),
                ("+3", false),
                ("+4", false),
                ("+5", false),
                ("+6", false),
            ],
        )];
        let item = |line: &str, mark, fine| Item {
            part: Part {
                path: "a".into(),
                hunk: Some(agents::Hunk {
                    lines: vec![line.into()],
                }),
            },
            mark,
            fine,
            tried: false,
            edited: false,
        };
        let items = [
            item("+1", Mark::Proven(String::new()), false),
            item("+2", Mark::Loose, false),
            item("+3", Mark::Loose, false),
            item("+4", Mark::Loose, true),
            item("+5", Mark::Builds(String::new()), false),
            item("+6", Mark::Unread, false),
        ];
        let t = tally(&rows, items.iter());
        assert_eq!(
            summary(&t),
            "1 proven · 1 loose · 1 build only · 1 not read · 1 fine"
        );
        let (text, rest) = score(&t);
        assert_eq!(text, "1 of 5 changes proven");
        assert_eq!(rest, "1 loose · 1 build only · 1 not read · 1 fine");
        let tests_only = Mark::Unknown("This is a test itself.".into());
        let t = Tally::of([(&tests_only, false)].into_iter());
        assert_eq!(
            score(&t),
            ("No change could be judged".into(), "1 not checked".into())
        );
    }
}
