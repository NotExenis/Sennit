//! The Attempts page: one task given to several accounts at once, each working in its own copy
//! of the project (`crate::attempts`). When an agent is done, its copy is checked with the
//! project's test command; the page compares the results and applies the one the user keeps.
use super::chat_tabs::ChatTab;
use super::{Screen, Status, Workbench};
use crate::attempts::{self, Changes};
use crate::widgets;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use store::{Account, Attempt, AttemptGroup, Db};

/// Files listed per attempt before "and n more".
const FILES_SHOWN: usize = 8;
/// Lines of a failed check's output shown on the page.
const OUTPUT_LINES: usize = 8;

pub(crate) struct Attempts {
    pub(crate) groups: Vec<Group>,
    /// The form for a new task is open, with these accounts ticked.
    pub(crate) picked: Option<BTreeSet<i64>>,
    pub(crate) prompt: Entity<TextareaState>,
    pub(crate) check: Entity<InputState>,
    pub(crate) notice: String,
    /// Copies are being made for a new task.
    pub(crate) starting: bool,
    /// "Discard all" was clicked once for this group.
    pub(crate) confirm_discard: Option<i64>,
}

pub(crate) struct Group {
    pub(crate) row: AttemptGroup,
    pub(crate) entries: Vec<Entry>,
    /// Being kept or thrown away.
    pub(crate) busy: bool,
}

pub(crate) struct Entry {
    pub(crate) row: Attempt,
    /// What its copy changed, once looked at.
    pub(crate) changes: Option<Result<Changes, String>>,
    pub(crate) checking: bool,
}

impl Group {
    /// Where the open folder sits inside each copy.
    fn prefix(&self) -> PathBuf {
        Path::new(&self.row.folder)
            .strip_prefix(&self.row.repo)
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }
}

impl Attempts {
    pub(crate) fn new(db: &Db, window: &mut Window, cx: &mut App) -> Self {
        let groups = db
            .open_attempt_groups()
            .unwrap_or_default()
            .into_iter()
            .map(|(row, list)| Group {
                row,
                entries: list
                    .into_iter()
                    .map(|row| Entry {
                        row,
                        changes: None,
                        checking: false,
                    })
                    .collect(),
                busy: false,
            })
            .collect();
        Self {
            groups,
            picked: None,
            prompt: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(3, 12)
                    .placeholder("What should each account do?")
            }),
            check: cx.new(|cx| {
                InputState::new(window, cx).placeholder("For example cargo test or npm test")
            }),
            notice: String::new(),
            starting: false,
            confirm_discard: None,
        }
    }
}

fn check_key(folder: &Path) -> String {
    format!("attempt_check {}", folder.display())
}

/// The last lines of a check's output.
fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// "3 files, +40 −2".
pub(crate) fn changes_label(c: &Changes) -> String {
    if c.files.is_empty() {
        return "No changes".into();
    }
    let (added, removed) = c.totals();
    let files = match c.files.len() {
        1 => "1 file".to_string(),
        n => format!("{n} files"),
    };
    format!("{files}, +{added} \u{2212}{removed}")
}

/// What one attempt is doing, for its card.
#[derive(Debug, PartialEq)]
enum State {
    Working,
    Asking,
    Checking,
    Done,
}

impl Workbench {
    /// Shows the page; with nothing on it yet, the form for a new task opens.
    pub(crate) fn open_attempts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Attempts;
        if self.attempts.groups.is_empty() && self.attempts.picked.is_none() {
            self.new_attempt_form(window, cx);
        }
        cx.notify();
    }

    /// Opens the form with what is in the composer and the account in use.
    pub(crate) fn new_attempt_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Attempts;
        let ready = |id: &i64| {
            self.accounts
                .iter()
                .any(|r| r.account.id == *id && r.status == Status::Ready)
        };
        self.attempts.picked = Some(self.selected.filter(ready).into_iter().collect());
        let typed = self.chat_input.read(cx).value().trim().to_string();
        if !typed.is_empty() {
            self.attempts
                .prompt
                .update(cx, |s, cx| s.set_value(typed, window, cx));
        }
        self.attempts.notice.clear();
        if let Some(folder) = self.workspace.clone().filter(|_| self.remote.is_none()) {
            let saved = self.db.get_setting(&check_key(&folder)).ok().flatten();
            match saved {
                Some(cmd) => self
                    .attempts
                    .check
                    .update(cx, |s, cx| s.set_value(cmd, window, cx)),
                None => {
                    cx.spawn_in(window, async move |this, cx| {
                        let guess = cx
                            .background_spawn(async move { attempts::guess_check(&folder) })
                            .await;
                        this.update_in(cx, |this, window, cx| {
                            this.attempts
                                .check
                                .update(cx, |s, cx| s.set_value(guess, window, cx));
                        })
                        .ok();
                    })
                    .detach();
                }
            }
        }
        cx.notify();
    }

    /// The folder an attempt's chat works in, if `chat_id` belongs to one still open.
    pub(crate) fn attempt_dir_for(&self, chat_id: i64) -> Option<PathBuf> {
        self.attempts.groups.iter().find_map(|g| {
            let e = g.entries.iter().find(|e| e.row.chat_id == Some(chat_id))?;
            Some(Path::new(&e.row.dir).join(g.prefix()))
        })
    }

    fn find_attempt(&mut self, group: i64, attempt: i64) -> Option<(&mut Group, usize)> {
        let g = self
            .attempts
            .groups
            .iter_mut()
            .find(|g| g.row.id == group)?;
        let i = g.entries.iter().position(|e| e.row.id == attempt)?;
        Some((g, i))
    }

    fn attempt_state(&self, e: &Entry) -> State {
        match e.row.chat_id {
            Some(id) if self.runs.get(&id).is_some_and(|r| !r.questions.is_empty()) => {
                State::Asking
            }
            Some(id) if self.runs.get(&id).is_some_and(|r| !r.waiting) => State::Working,
            Some(id) if self.approvals.contains_key(&id) => State::Asking,
            Some(id) if self.runs.contains_key(&id) => State::Working,
            _ if e.checking => State::Checking,
            _ => State::Done,
        }
    }

    /// Makes the copies, then starts a chat in each.
    pub(crate) fn start_attempts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.attempts.starting {
            return;
        }
        let prompt = self.attempts.prompt.read(cx).value().trim().to_string();
        let check = self.attempts.check.read(cx).value().trim().to_string();
        let picked = self.attempts.picked.clone().unwrap_or_default();
        let accounts: Vec<Account> = self
            .accounts
            .iter()
            .filter(|r| picked.contains(&r.account.id) && r.status == Status::Ready)
            .map(|r| r.account.clone())
            .collect();
        let folder = self.workspace.clone().filter(|_| self.remote.is_none());
        let problem = match &folder {
            None => {
                Some("Open a local folder first: each account gets a copy of it, made with git.")
            }
            Some(_) if prompt.is_empty() => Some("Write the task first."),
            Some(_) if accounts.is_empty() => Some("Tick at least one signed-in account."),
            _ => None,
        };
        if let Some(p) = problem {
            self.attempts.notice = p.into();
            cx.notify();
            return;
        }
        let Some(folder) = folder else { return };
        let _ = self.db.set_setting(&check_key(&folder), &check);
        self.attempts.starting = true;
        self.attempts.notice = "Making a copy of the folder for each account…".into();
        cx.notify();

        let data = self.root.clone();
        let count = accounts.len();
        cx.spawn_in(window, async move |this, cx| {
            let f = folder.clone();
            let scratch = data.join("attempts").join("tmp");
            let prepared = cx
                .background_spawn(async move {
                    let repo = attempts::repo_of(&f)?;
                    let base = attempts::snapshot(&repo.root, &scratch)?;
                    Ok::<_, String>((repo, base))
                })
                .await;
            let made = this.update(cx, |this, _| {
                let (repo, base) = prepared?;
                // The top as seen from the open folder, so the folder's place in it is
                // a plain prefix even through symbolic links.
                let depth = repo.prefix.components().count();
                let top = folder.ancestors().nth(depth).unwrap_or(&repo.root);
                let group = this
                    .db
                    .create_attempt_group(
                        &folder.to_string_lossy(),
                        &top.to_string_lossy(),
                        &base,
                        &prompt,
                        &check,
                    )
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>((group, repo.root))
            });
            let (group, root) = match made {
                Ok(Ok(m)) => m,
                Ok(Err(e)) => {
                    this.update(cx, |this, cx| {
                        this.attempts.starting = false;
                        this.attempts.notice = format!("Could not make the copies: {e}");
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Err(_) => return,
            };
            let (gid, base) = (group.id, group.base.clone());
            let copies = cx
                .background_spawn(async move {
                    attempts::pin(&root, gid, &base)?;
                    let mut dirs: Vec<PathBuf> = Vec::new();
                    for n in 1..=count {
                        let dir = attempts::copy_dir(&data, gid, n);
                        if let Err(e) = attempts::add_copy(&root, &dir, &base) {
                            for d in &dirs {
                                let _ = attempts::remove_copy(&root, d);
                            }
                            attempts::unpin(&root, gid);
                            return Err(e);
                        }
                        dirs.push(dir);
                    }
                    Ok(dirs)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.attempts.starting = false;
                match copies {
                    Ok(dirs) => this.launch_attempts(group, accounts, dirs, window, cx),
                    Err(e) => {
                        let _ = this.db.close_attempt_group(group.id, None);
                        this.attempts.notice = format!("Could not make the copies: {e}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// One chat per account, each in its copy, all sent the task.
    fn launch_attempts(
        &mut self,
        group: AttemptGroup,
        accounts: Vec<Account>,
        dirs: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = super::chat::title_from(&group.prompt);
        let prompt = group.prompt.clone();
        let mut entries = Vec::new();
        for (account, dir) in accounts.iter().zip(dirs) {
            let name = format!("{title} · {}", account.name);
            let Ok(chat) = self.db.create_chat(&name) else {
                continue;
            };
            let _ = self.db.set_chat_account(chat.id, account.id);
            let _ = self.db.set_chat_folder(chat.id, &group.folder);
            let dir = dir.to_string_lossy();
            let Ok(row) = self.db.add_attempt(group.id, chat.id, &account.name, &dir) else {
                continue;
            };
            if self.open_chats.iter().all(|t| t.id != Some(chat.id)) {
                self.open_chats.push(ChatTab {
                    id: Some(chat.id),
                    title: name,
                });
            }
            entries.push(Entry {
                row,
                changes: None,
                checking: false,
            });
        }
        let chats: Vec<i64> = entries.iter().filter_map(|e| e.row.chat_id).collect();
        self.attempts.groups.push(Group {
            row: group,
            entries,
            busy: false,
        });
        self.refresh_chats(cx);
        for id in chats {
            self.dispatch(Some(id), prompt.clone(), &[], window, cx);
        }
        // The task left the composer for the attempts.
        if self.chat_input.read(cx).value().trim() == prompt {
            self.chat_input
                .update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.attempts
            .prompt
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.attempts.picked = None;
        self.attempts.notice.clear();
        self.screen = Screen::Attempts;
    }

    /// A turn of some chat ended: if it is an attempt's and nothing waits for the user, its
    /// copy is looked at and checked.
    pub(crate) fn attempt_turn_ended(
        &mut self,
        chat_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.runs.contains_key(&chat_id) || self.approvals.contains_key(&chat_id) {
            return;
        }
        let found = self.attempts.groups.iter().find_map(|g| {
            let e = g.entries.iter().find(|e| e.row.chat_id == Some(chat_id))?;
            Some((g.row.id, e.row.id))
        });
        if let Some((g, a)) = found {
            self.inspect_attempt(g, a, true, window, cx);
        }
    }

    /// Reads what every open attempt changed (after a restart).
    pub(crate) fn inspect_all_attempts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<(i64, i64)> = self
            .attempts
            .groups
            .iter()
            .flat_map(|g| g.entries.iter().map(|e| (g.row.id, e.row.id)))
            .collect();
        for (g, a) in ids {
            self.inspect_attempt(g, a, false, window, cx);
        }
    }

    /// Reads what an attempt changed and, with `check`, runs the check on it.
    fn inspect_attempt(
        &mut self,
        group: i64,
        attempt: i64,
        check: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scratch = self.root.join("attempts").join("tmp");
        let Some((g, i)) = self.find_attempt(group, attempt) else {
            return;
        };
        let e = &mut g.entries[i];
        if e.checking {
            return;
        }
        e.checking = true;
        let dir = PathBuf::from(&e.row.dir);
        let base = g.row.base.clone();
        let command = check.then(|| g.row.check.clone()).filter(|c| !c.is_empty());
        let run_in = dir.join(g.prefix());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let (changes, result) = cx
                .background_spawn(async move {
                    let changes = attempts::changes(&dir, &base, &scratch);
                    let changed = changes.as_ref().is_ok_and(|c| !c.files.is_empty());
                    let result = command
                        .filter(|_| changed)
                        .map(|c| attempts::run_check(&run_in, &c, attempts::CHECK_TIMEOUT));
                    (changes, result)
                })
                .await;
            this.update(cx, |this, cx| {
                let db_row = {
                    let Some((g, i)) = this.find_attempt(group, attempt) else {
                        return;
                    };
                    let e = &mut g.entries[i];
                    e.checking = false;
                    e.changes = Some(changes);
                    result.map(|r| {
                        e.row.check_ok = Some(r.ok);
                        e.row.check_output = r.output;
                        (e.row.id, r.ok, e.row.check_output.clone())
                    })
                };
                if let Some((id, ok, output)) = db_row {
                    let _ = this.db.set_attempt_check(id, Some(ok), &output);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Applies attempt `attempt` to the folder, then removes every copy of its group.
    pub(crate) fn keep_attempt(
        &mut self,
        group: i64,
        attempt: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scratch = self.root.join("attempts").join("tmp");
        let data = self.root.clone();
        let Some(g) = self.attempts.groups.iter().find(|g| g.row.id == group) else {
            return;
        };
        let Some(kept) = g.entries.iter().find(|e| e.row.id == attempt) else {
            return;
        };
        let (dir, name) = (PathBuf::from(&kept.row.dir), kept.row.account_name.clone());
        let (repo, base) = (PathBuf::from(&g.row.repo), g.row.base.clone());
        let all: Vec<PathBuf> = g
            .entries
            .iter()
            .map(|e| PathBuf::from(&e.row.dir))
            .collect();
        self.end_group_runs(group, cx);
        if let Some(g) = self.attempts.groups.iter_mut().find(|g| g.row.id == group) {
            g.busy = true;
        }
        cx.spawn_in(window, async move |this, cx| {
            let r = repo.clone();
            let applied = cx
                .background_spawn(async move {
                    let c = attempts::changes(&dir, &base, &scratch)?;
                    attempts::keep(&r, &c.patch)?;
                    attempts::remove_group(&r, &data, group, &all);
                    Ok::<_, String>(c)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                match applied {
                    Ok(c) => {
                        let _ = this.db.close_attempt_group(group, Some(attempt));
                        this.attempts.groups.retain(|g| g.row.id != group);
                        this.attempts.notice = format!(
                            "Kept the changes from “{name}” ({}). The copies are removed; the chats stay in your history.",
                            changes_label(&c)
                        );
                        for f in &c.files {
                            this.refresh_after_disk_change(&repo.join(&f.path), window, cx);
                        }
                    }
                    Err(e) => {
                        if let Some(g) = this.attempts.groups.iter_mut().find(|g| g.row.id == group)
                        {
                            g.busy = false;
                        }
                        this.attempts.notice = format!("Could not keep it: {e}");
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Throws every attempt of a group away.
    pub(crate) fn discard_attempts(
        &mut self,
        group: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The first click only asks: the agents' work is gone afterwards.
        if self.attempts.confirm_discard != Some(group) {
            self.attempts.confirm_discard = Some(group);
            cx.notify();
            return;
        }
        self.attempts.confirm_discard = None;
        let data = self.root.clone();
        let Some(g) = self.attempts.groups.iter_mut().find(|g| g.row.id == group) else {
            return;
        };
        g.busy = true;
        let repo = PathBuf::from(&g.row.repo);
        let all: Vec<PathBuf> = g
            .entries
            .iter()
            .map(|e| PathBuf::from(&e.row.dir))
            .collect();
        self.end_group_runs(group, cx);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_spawn(async move {
                attempts::remove_group(&repo, &data, group, &all);
            })
            .await;
            this.update(cx, |this, cx| {
                let _ = this.db.close_attempt_group(group, None);
                this.attempts.groups.retain(|g| g.row.id != group);
                this.attempts.notice =
                    "The attempts are thrown away; their chats stay in your history.".into();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stops the group's replies and forgets their questions: their copies are going away.
    fn end_group_runs(&mut self, group: i64, cx: &mut Context<Self>) {
        let chats: Vec<i64> = self
            .attempts
            .groups
            .iter()
            .filter(|g| g.row.id == group)
            .flat_map(|g| g.entries.iter().filter_map(|e| e.row.chat_id))
            .collect();
        for id in chats {
            self.stop_chat(id, cx);
            self.approvals.remove(&id);
            self.queued.retain(|q| q.chat_id != id);
        }
    }

    /// Opens a file of an attempt's copy in the editor.
    fn open_attempt_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Workbench;
        self.open_file(path, window, cx);
    }

    /// Writes an attempt's whole patch next to its copy and opens it.
    fn open_attempt_diff(
        &mut self,
        group: i64,
        attempt: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((g, i)) = self.find_attempt(group, attempt) else {
            return;
        };
        let Some(Ok(c)) = &g.entries[i].changes else {
            return;
        };
        let patch = c.patch.clone();
        let dir = PathBuf::from(&g.entries[i].row.dir);
        let file = dir.with_extension("diff");
        cx.spawn_in(window, async move |this, cx| {
            let f = file.clone();
            let written = cx
                .background_spawn(async move { std::fs::write(&f, patch) })
                .await;
            this.update_in(cx, |this, window, cx| match written {
                Ok(()) => this.open_attempt_file(file, window, cx),
                Err(e) => {
                    this.attempts.notice = format!("Could not write the diff: {e}");
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn toggle_attempt_account(&mut self, id: i64, cx: &mut Context<Self>) {
        if let Some(set) = &mut self.attempts.picked {
            if !set.remove(&id) {
                set.insert(id);
            }
        }
        cx.notify();
    }

    // ---- view ----

    pub(crate) fn view_attempts(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let actions = div()
            .flex()
            .gap_2()
            .when(self.attempts.picked.is_none(), |d| {
                d.child(
                    Button::new("attempt-new")
                        .small()
                        .primary()
                        .icon(Icon::new(IconName::Plus))
                        .label("New task")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.new_attempt_form(window, cx)),
                        ),
                )
            })
            .child(
                widgets::icon_button("attempts-back", IconName::X, "Close").on_click(cx.listener(
                    |this, _, _w, cx| {
                        this.screen = Screen::Workbench;
                        cx.notify();
                    },
                )),
            );
        let mut page = div()
            .w_full()
            .max_w(px(1100.))
            .flex()
            .flex_col()
            .gap_5()
            .p_8()
            .child(widgets::page_header(
                "Attempts",
                "Give one task to several accounts at once. Each works in its own copy of this folder, so they cannot get in each other's way or touch your files. Compare what they did and keep the one you like.",
                actions,
                &theme,
            ));
        if !self.attempts.notice.is_empty() {
            let color = if self.attempts.notice.starts_with("Could not") {
                theme.danger
            } else {
                theme.info
            };
            page = page.child(widgets::banner(self.attempts.notice.clone(), color));
        }
        if self.attempts.picked.is_some() {
            page = page.child(self.attempt_form(cx));
        }
        if self.attempts.groups.is_empty() && self.attempts.picked.is_none() {
            page = page.child(widgets::empty_state(
                IconName::Columns2,
                "No attempts running",
                "Start a task with New task, or with the button next to the chat's paperclip.",
                &theme,
            ));
        }
        let ids: Vec<i64> = self
            .attempts
            .groups
            .iter()
            .rev()
            .map(|g| g.row.id)
            .collect();
        for id in ids {
            if let Some(card) = self.attempt_group_card(id, cx) {
                page = page.child(card);
            }
        }
        div()
            .id("attempts-page")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(page)
    }

    fn attempt_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let picked = self.attempts.picked.clone().unwrap_or_default();
        let mut chips = div().flex().flex_wrap().gap_2();
        let ready: Vec<_> = self
            .accounts
            .iter()
            .filter(|r| r.status == Status::Ready)
            .collect();
        for r in &ready {
            let id = r.account.id;
            let label = format!("{} ({})", r.account.name, r.account.provider.label());
            chips = chips.child(widgets::chip(
                ("attempt-account", id as usize),
                label,
                picked.contains(&id),
                &theme,
                cx.listener(move |this, _, _w, cx| this.toggle_attempt_account(id, cx)),
            ));
        }
        if ready.is_empty() {
            chips = chips.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("No signed-in account. Add one under Accounts."),
            );
        }
        let n = ready
            .iter()
            .filter(|r| picked.contains(&r.account.id))
            .count();
        let cost = match n {
            0 => "Tick the accounts that should try it.".to_string(),
            1 => "Uses one reply on 1 account. Tick more to compare.".to_string(),
            n => format!("Uses one reply on each of {n} accounts."),
        };
        let label = |t: &'static str| div().text_sm().font_weight(FontWeight::MEDIUM).child(t);
        let hint = |t: &'static str| div().text_xs().text_color(theme.muted_foreground).child(t);
        widgets::card(&theme)
            .gap_3()
            .child(label("Task"))
            .child(
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.input)
                    .bg(theme.background)
                    .p_2()
                    .child(Textarea::new(&self.attempts.prompt).appearance(false).bordered(false)),
            )
            .child(label("Accounts"))
            .child(chips)
            .child(hint(
                "Each one uses the model and effort picked for its kind of account in the chat.",
            ))
            .child(label("Check"))
            .child(Input::new(&self.attempts.check))
            .child(hint(
                "Runs in each copy when its agent is done, to see whether the result works. Leave it empty to skip.",
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(cost),
                    )
                    .child(
                        Button::new("attempt-cancel")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _w, cx| {
                                this.attempts.picked = None;
                                this.attempts.notice.clear();
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("attempt-start")
                            .small()
                            .primary()
                            .icon(Icon::new(IconName::Columns2))
                            .label(if self.attempts.starting {
                                "Making copies…"
                            } else {
                                "Start"
                            })
                            .disabled(self.attempts.starting || n == 0)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.start_attempts(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn attempt_group_card(&self, id: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let g = self.attempts.groups.iter().find(|g| g.row.id == id)?;
        let check_line = if g.row.check.is_empty() {
            "No check".to_string()
        } else {
            format!("Check: {}", g.row.check)
        };
        let mut columns = div().flex().flex_wrap().gap_3();
        for (i, e) in g.entries.iter().enumerate() {
            columns = columns.child(self.attempt_column(g, i, e, cx));
        }
        let busy = g.busy;
        Some(
            widgets::card(&theme)
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .line_clamp(3)
                                        .child(g.row.prompt.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(check_line),
                                ),
                        )
                        .child(
                            Button::new(("attempt-discard", id as usize))
                                .small()
                                .danger()
                                .label(if self.attempts.confirm_discard == Some(id) {
                                    "Click again to discard"
                                } else {
                                    "Discard all"
                                })
                                .tooltip("Stop them and remove the copies; the chats stay")
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.discard_attempts(id, window, cx)
                                })),
                        ),
                )
                .child(columns)
                .into_any_element(),
        )
    }

    fn attempt_column(&self, g: &Group, i: usize, e: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (gid, aid) = (g.row.id, e.row.id);
        let key = (gid * 1000 + i as i64) as usize;
        let state = self.attempt_state(e);
        let (status, color) = match (&state, &e.changes) {
            (State::Working, _) => ("Working…".to_string(), theme.info),
            (State::Asking, _) => (
                "Waiting for your answer in its chat".to_string(),
                theme.warning,
            ),
            (State::Checking, _) => ("Looking at the result…".to_string(), theme.info),
            (State::Done, None) => ("Not looked at yet".to_string(), theme.muted_foreground),
            (State::Done, Some(Err(err))) => (err.clone(), theme.danger),
            (State::Done, Some(Ok(c))) => (changes_label(c), theme.foreground),
        };
        // Nothing changed, nothing to check.
        let unchanged = matches!(&e.changes, Some(Ok(c)) if c.files.is_empty());
        let check = match e.row.check_ok {
            _ if g.row.check.is_empty() || unchanged => None,
            Some(true) => Some(("Check passed", theme.success)),
            Some(false) => Some(("Check failed", theme.danger)),
            None => Some(("Not checked yet", theme.muted_foreground)),
        };
        let done = state == State::Done && !g.busy;
        let changed = matches!(&e.changes, Some(Ok(c)) if !c.files.is_empty());

        let mut files = div().flex().flex_col();
        if let Some(Ok(c)) = &e.changes {
            let base = PathBuf::from(&e.row.dir);
            for (j, f) in c.files.iter().take(FILES_SHOWN).enumerate() {
                let path = base.join(&f.path);
                let lines = f
                    .lines
                    .map_or("binary".to_string(), |(a, r)| format!("+{a} \u{2212}{r}"));
                files = files.child(
                    div()
                        .id(("attempt-file", key * 100 + j))
                        .flex()
                        .gap_2()
                        .text_xs()
                        .px_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|d| d.bg(theme.list_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_attempt_file(path.clone(), window, cx)
                        }))
                        .child(div().flex_1().min_w_0().truncate().child(f.path.clone()))
                        .child(
                            div()
                                .flex_none()
                                .text_color(theme.muted_foreground)
                                .child(lines),
                        ),
                );
            }
            if c.files.len() > FILES_SHOWN {
                files = files.child(
                    div()
                        .text_xs()
                        .px_1()
                        .text_color(theme.muted_foreground)
                        .child(format!("and {} more", c.files.len() - FILES_SHOWN)),
                );
            }
        }
        let output = (e.row.check_ok == Some(false) && !e.row.check_output.is_empty()).then(|| {
            div()
                .text_xs()
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.muted_foreground)
                .p_2()
                .rounded_md()
                .bg(theme.background)
                .overflow_hidden()
                .child(last_lines(&e.row.check_output, OUTPUT_LINES))
        });
        let chat = e.row.chat_id;
        let mut buttons = div().flex().flex_wrap().gap_1p5();
        buttons = buttons.child(
            Button::new(("attempt-keep", key))
                .small()
                .primary()
                .label("Keep this one")
                .tooltip("Apply its changes to your folder and remove all copies")
                .disabled(!done || !changed)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.keep_attempt(gid, aid, window, cx)),
                ),
        );
        buttons = buttons.child(
            Button::new(("attempt-chat", key))
                .small()
                .outline()
                .label("Open chat")
                .disabled(chat.is_none())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(id) = chat {
                        this.select_chat(id, window, cx);
                    }
                })),
        );
        if changed {
            buttons = buttons.child(
                Button::new(("attempt-diff", key))
                    .small()
                    .ghost()
                    .label("Whole diff")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_attempt_diff(gid, aid, window, cx)
                    })),
            );
        }
        if done && !g.row.check.is_empty() && !unchanged {
            buttons = buttons.child(
                Button::new(("attempt-recheck", key))
                    .small()
                    .ghost()
                    .label("Check again")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.inspect_attempt(gid, aid, true, window, cx)
                    })),
            );
        }

        div()
            .flex_1()
            .min_w(px(260.))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .child(e.row.account_name.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_sm()
                    .text_color(color)
                    .child(widgets::dot(color))
                    .child(div().min_w_0().child(status)),
            )
            .children(check.map(|(text, c)| {
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_sm()
                    .text_color(c)
                    .child(widgets::dot(c))
                    .child(text)
            }))
            .child(files)
            .children(output)
            .child(buttons)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attempts::FileStat;

    #[core::prelude::v1::test]
    fn labels_say_what_changed() {
        let file = |p: &str, lines| FileStat {
            path: p.into(),
            lines,
        };
        let mut c = Changes::default();
        assert_eq!(changes_label(&c), "No changes");
        c.files = vec![file("a", Some((3, 1)))];
        assert_eq!(changes_label(&c), "1 file, +3 \u{2212}1");
        c.files.push(file("b.png", None));
        assert_eq!(changes_label(&c), "2 files, +3 \u{2212}1");
        assert_eq!(last_lines("a\nb\nc", 2), "b\nc");
        assert_eq!(last_lines("a", 5), "a");
    }
}
