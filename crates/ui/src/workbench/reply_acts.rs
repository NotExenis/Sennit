//! What can be done with a reply: open the files it names, use its code blocks, quote it, and
//! the next steps offered after it.
use super::chat::mount_text;
use super::palette::Pick;
use super::scm::ScmDiff;
use super::{edit_ops, ChangeRow, Workbench};
use crate::apply_code::{self, Trouble};
use crate::reply_links::{self, Place};
use crate::shape::Corners as _;
use crate::{attempts, bridge};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::*;
use gpui_kit::*;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;
use store::Role;

/// How long to wait for a file to open before a code block is put in it.
const OPEN_CHECKS: usize = 100;
const OPEN_CHECK: Duration = Duration::from_millis(50);
/// Most files named in a reply that a block is tried in.
const FILES_TRIED: usize = 6;
/// Most files looked through for a path that is not where the reply says.
const FILES_MAX: usize = 20_000;

const CONTINUE: &str = "Continue where you stopped.";

/// The next steps that make sense after a reply.
struct Next {
    stopped: bool,
    /// The reply ends with a plan to carry out.
    plan: bool,
    changed: bool,
    /// The command that runs the tests.
    test: Option<String>,
}

/// A code block about to change a file, shown for the user to agree to.
pub struct CodeApply {
    path: PathBuf,
    /// The text the change was made for. If the file changes meanwhile, it is not applied.
    old: String,
    new: String,
    view: Entity<DiffState>,
    focus: FocusHandle,
}

/// A reply as shown: paths open files, code blocks have their buttons. `source` is the reply
/// they are part of; without it (still being written) a block can only be copied.
pub(super) fn reply_text(
    text: TextView,
    source: Option<SharedString>,
    wb: &WeakEntity<Workbench>,
) -> TextView {
    let to = wb.clone();
    let wb = wb.clone();
    text.on_link_click(move |url, event, window, cx| {
        if event.is_right_click() {
            return;
        }
        match reply_links::linked_place(url) {
            Some(place) => {
                to.update(cx, |wb, cx| wb.open_place(place, window, cx))
                    .ok();
            }
            // Ours, but not a path: nothing the system could open.
            None if url.starts_with(reply_links::SCHEME) => {}
            None => cx.open_url(url),
        }
    })
    .code_block_actions(move |block, _window, _cx| {
        let code = block.code().to_string();
        let lang = block.lang().unwrap_or_default().to_lowercase();
        code_buttons(code, lang, source.clone(), &wb)
    })
}

fn code_buttons(
    code: String,
    lang: String,
    source: Option<SharedString>,
    wb: &WeakEntity<Workbench>,
) -> AnyElement {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    code.hash(&mut h);
    let id = h.finish() as usize;
    let button = |name: &'static str, icon: IconName, tip: &'static str| {
        Button::new((name, id))
            .xsmall()
            .ghost()
            .icon(Icon::new(icon))
            .tooltip(tip)
    };
    let mut row = div().flex().items_center();
    if let Some(source) = source {
        if apply_code::is_shell(&lang) {
            let (wb, code) = (wb.clone(), code.clone());
            row = row.child(
                button("run-code", IconName::Terminal, "Run in a terminal").on_click(
                    move |_, window, cx| {
                        let commands = apply_code::commands(&code);
                        wb.update(cx, |wb, cx| wb.run_call_again(commands, window, cx))
                            .ok();
                    },
                ),
            );
        } else {
            let (to, text, lang) = (wb.clone(), code.clone(), lang);
            row = row.child(
                button(
                    "apply-code",
                    IconName::Check,
                    "Apply to the file (shows the change first)",
                )
                .on_click(move |_, window, cx| {
                    let named = reply_links::files_of_block(&source, &text);
                    let (text, lang) = (text.clone(), lang.clone());
                    to.update(cx, |wb, cx| wb.apply_block(named, text, lang, window, cx))
                        .ok();
                }),
            );
            let (to, text) = (wb.clone(), code.clone());
            row = row.child(
                button("insert-code", IconName::TextCursorInput, "Insert at cursor").on_click(
                    move |_, window, cx| {
                        to.update(cx, |wb, cx| wb.insert_code(&text, window, cx))
                            .ok();
                    },
                ),
            );
            let (to, text) = (wb.clone(), code.clone());
            row = row.child(
                button("new-file-code", IconName::FilePlus, "Put in a new file").on_click(
                    move |_, window, cx| {
                        to.update(cx, |wb, cx| wb.code_to_new_file(&text, window, cx))
                            .ok();
                    },
                ),
            );
        }
    }
    row.child(
        button("copy-code", IconName::Copy, "Copy code").on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
        }),
    )
    .into_any_element()
}

/// Finds a file named in a reply. Reads the disk.
fn find_file(path: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    let there = |all: Vec<PathBuf>| all.into_iter().find(|p| p.is_file());
    there(reply_links::candidates(path, folders, &[])).or_else(|| {
        folders.iter().find_map(|folder| {
            let files = crate::workspace::list_files(folder, FILES_MAX).0;
            there(reply_links::candidates(path, &[], &files))
        })
    })
}

/// The first of the files a block can belong to where it has a place, with the open file as the
/// last guess. Without any, the likeliest one, so the user hears why. Reads the disk.
fn fitting_file(
    named: &[String],
    open: Option<PathBuf>,
    folders: &[PathBuf],
    code: &str,
    lang: &str,
) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = named
        .iter()
        .take(FILES_TRIED)
        .filter_map(|n| find_file(n, folders))
        .collect();
    files.extend(open.filter(|o| o.is_file()));
    let fits = |f: &PathBuf| {
        let text = std::fs::read_to_string(f).unwrap_or_default();
        // A file that has the code already is the right one too.
        !text.trim().is_empty()
            && matches!(
                apply_code::apply(&text, code, lang),
                Ok(_) | Err(Trouble::Same)
            )
    };
    match files.iter().position(fits) {
        Some(i) => Some(files.swap_remove(i)),
        None => files.into_iter().next(),
    }
}

/// `text` as a Markdown quote.
pub(super) fn quoted(text: &str) -> String {
    text.trim()
        .lines()
        .map(|l| format!("> {l}").trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A changed file for the review: the parts of it that still stand.
struct Reviewed {
    rel: String,
    path: PathBuf,
    created: bool,
    hunks: Vec<agents::Hunk>,
}

impl Reviewed {
    fn of(row: &ChangeRow, rel: String) -> Option<Self> {
        let hunks = if row.hunks.is_empty() {
            vec![agents::Hunk {
                lines: row.diff.clone(),
            }]
        } else {
            let kept = row.hunks.iter().filter(|(_, undone)| !undone);
            kept.map(|(h, _)| h.clone()).collect()
        };
        (!row.reverted).then(|| Reviewed {
            rel,
            path: row.path.clone(),
            created: row.created,
            hunks,
        })
    }
}

/// The changes of a reply as one patch. Line numbers come from where each part is in the file
/// now (`read`), as the CLIs do not report them.
fn review_patch(files: &[Reviewed], read: impl Fn(&Path) -> Option<String>) -> String {
    let mut out = String::new();
    for row in files {
        let rel = &row.rel;
        let now = read(&row.path).unwrap_or_default();
        let now: Vec<&str> = now.lines().collect();
        let from = if row.created {
            "/dev/null".into()
        } else {
            format!("a/{rel}")
        };
        let kind = if row.created {
            "new file mode 100644\n"
        } else {
            ""
        };
        out.push_str(&format!(
            "diff --git a/{rel} b/{rel}\n{kind}--- {from}\n+++ b/{rel}\n"
        ));
        let (mut next, mut grown) = (0usize, 0isize);
        for hunk in &row.hunks {
            let (old, new) = (hunk.old_lines(), hunk.new_lines());
            let at = (next..=now.len().saturating_sub(new.len()))
                .find(|i| now[*i..].starts_with(&new[..]))
                .unwrap_or(next);
            let start = |line: usize, len: usize| if len == 0 { line } else { line + 1 };
            let old_at = (at as isize - grown).max(0) as usize;
            out.push_str(&format!(
                "@@ -{},{} +{},{} @@\n",
                start(old_at, old.len()),
                old.len(),
                start(at, new.len()),
                new.len()
            ));
            for l in &hunk.lines {
                out.push_str(l);
                out.push('\n');
            }
            next = at + new.len();
            grown += new.len() as isize - old.len() as isize;
        }
    }
    out
}

/// A box over the whole window. A click beside it closes it.
pub(super) fn over_everything(
    id: &'static str,
    content: AnyElement,
    window: &Window,
    cx: &mut Context<Workbench>,
    close: impl Fn(&mut Workbench, &mut Context<Workbench>) + 'static,
) -> AnyElement {
    let theme = cx.theme().clone();
    let size = window.viewport_size();
    // Never larger than the window, however small it is.
    let (vw, vh) = (f32::from(size.width), f32::from(size.height));
    let w = (vw - if vw < 700. { 24. } else { 120. }).clamp(200., 1100.);
    let h = (vh - if vh < 500. { 24. } else { 140. }).clamp(150., 800.);
    div()
        .id(id)
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_center()
        .bg(theme.overlay)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                close(this, cx);
                cx.notify();
            }),
        )
        .child(
            div()
                .w(px(w))
                .h(px(h))
                .corners_xl()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
                .child(content),
        )
        .into_any_element()
}

impl Workbench {
    /// The folders a path in this chat can be relative to.
    fn reply_folders(&self) -> Vec<PathBuf> {
        let mut folders = vec![self.shown_chat_dir()];
        if let Some(open) = self.workspace.clone().filter(|w| !folders.contains(w)) {
            folders.push(open);
        }
        folders
    }

    /// Calls `then` with the file `path` stands for, or says that there is none.
    fn with_reply_file(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let there = self.server_of(self.current);
        if let (Some(there), Some(id)) = (&there, self.current) {
            if let Err(why) = self.files_of(id) {
                self.info_notice = why;
                cx.notify();
                return;
            }
            // On a server only as written: listing its folders is slow.
            let mount = self.mount.as_ref().map(|m| {
                (
                    m.path.to_string_lossy().into_owned(),
                    m.remote_root.to_string_lossy().into_owned(),
                )
            });
            let path = PathBuf::from(mount_text(&mount, &path));
            let base = PathBuf::from(&there.folder);
            then(self, base.join(path), window, cx);
            return;
        }
        if self.remote.is_some() {
            self.info_notice = "That file is on this PC. Open the chat's folder first.".into();
            cx.notify();
            return;
        }
        let folders = self.reply_folders();
        cx.spawn_in(window, async move |this, cx| {
            let asked = path.clone();
            let found = cx
                .background_spawn(async move { find_file(&asked, &folders) })
                .await;
            this.update_in(cx, |this, window, cx| match found {
                Some(file) => then(this, file, window, cx),
                None => {
                    this.info_notice = format!("There is no file {path} here.");
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens a file named in a reply.
    pub(super) fn open_place(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let line = place.line.map(|l| l - 1);
        self.with_reply_file(place.path, window, cx, move |this, file, window, cx| {
            this.screen = super::Screen::Workbench;
            this.open_file_at(file, line, window, cx);
        });
    }

    /// The text tab that is open, also behind the Agent view.
    fn open_text_tab(&self) -> Option<usize> {
        self.tabs
            .get(self.active)
            .filter(|t| t.image.is_none())
            .map(|_| self.active)
    }

    pub(super) fn insert_code(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.open_text_tab() else {
            self.info_notice = "Open the file it should go in first.".into();
            cx.notify();
            return;
        };
        self.leave_agent_view(cx);
        let editor = self.tabs[i].in_use().clone();
        editor.update(cx, |s, cx| {
            s.replace(code.to_string(), window, cx);
            s.focus(window, cx);
        });
    }

    pub(super) fn code_to_new_file(
        &mut self,
        code: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_untitled(window, cx);
        if let Some(t) = self.tabs.get(self.active) {
            let text = format!("{}\n", code.trim_end());
            t.in_use()
                .clone()
                .update(cx, |s, cx| s.replace(text, window, cx));
        }
    }

    /// Shows what a code block would change, in the file the reply names or else the open one.
    pub(super) fn apply_block(
        &mut self,
        named: Vec<String>,
        code: String,
        lang: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (named.first().cloned(), self.open_text_tab()) {
            (Some(path), _) if self.remote.is_some() => {
                self.with_reply_file(path, window, cx, move |this, file, window, cx| {
                    this.open_and_preview(file, code, lang, window, cx)
                })
            }
            (Some(first), open) => {
                let folders = self.reply_folders();
                let open = open.map(|i| self.tabs[i].path.clone());
                cx.spawn_in(window, async move |this, cx| {
                    let (text, kind) = (code.clone(), lang.clone());
                    let found = cx
                        .background_spawn(async move {
                            fitting_file(&named, open, &folders, &text, &kind)
                        })
                        .await;
                    this.update_in(cx, |this, window, cx| match found {
                        Some(file) => this.open_and_preview(file, code, lang, window, cx),
                        None => {
                            this.info_notice = format!("There is no file {first} here.");
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
            (None, Some(i)) => {
                let path = self.tabs[i].path.clone();
                self.preview_block(path, &code, &lang, window, cx);
            }
            (None, None) => {
                self.info_notice =
                    "The reply does not say which file this is for. Open the file first.".into();
                cx.notify();
            }
        }
    }

    fn open_and_preview(
        &mut self,
        path: PathBuf,
        code: String,
        lang: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.screen = super::Screen::Workbench;
        self.open_file(path.clone(), window, cx);
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..OPEN_CHECKS {
                let shown = this.update_in(cx, |this, window, cx| {
                    let open = this.tabs.iter().any(|t| t.path == path);
                    if open {
                        this.preview_block(path.clone(), &code, &lang, window, cx);
                    }
                    open
                });
                // When the file cannot be opened, the editor says why.
                if shown.unwrap_or(true) {
                    return;
                }
                cx.background_executor().timer(OPEN_CHECK).await;
            }
        })
        .detach();
    }

    fn preview_block(
        &mut self,
        path: PathBuf,
        code: &str,
        lang: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter().find(|t| t.path == path) else {
            return;
        };
        let old = tab.in_use().read(cx).value().to_string();
        let name = self.shown_name(&path);
        let result = apply_code::apply(&old, code, lang).and_then(|new| {
            let files = DiffFile::parse(&apply_code::patch(&name, &old, &new))
                .map_err(|_| Trouble::NotFound)?;
            Ok((new, files))
        });
        match result {
            Ok((new, files)) => {
                let view = cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Split));
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                self.code_apply = Some(CodeApply {
                    path,
                    old,
                    new,
                    view,
                    focus,
                });
            }
            Err(why) => self.info_notice = why.message().into(),
        }
        cx.notify();
    }

    /// A file as the user knows it: from the open folder on.
    pub(super) fn shown_name(&self, path: &Path) -> String {
        let open = self.workspace.as_deref();
        let rel = open.and_then(|w| path.strip_prefix(w).ok());
        rel.unwrap_or(path).to_string_lossy().replace('\\', "/")
    }

    fn confirm_apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.code_apply.take() else {
            return;
        };
        cx.notify();
        let Some(i) = self.tabs.iter().position(|t| t.path == a.path) else {
            return;
        };
        let editor = self.tabs[i].in_use().clone();
        if editor.read(cx).value().as_ref() != a.old.as_str() {
            self.info_notice = "The file changed meanwhile, so nothing was applied.".into();
            return;
        }
        self.leave_agent_view(cx);
        self.activate_tab(i, cx);
        let edit = edit_ops::diff_edit(&a.old, &a.new, Vec::new());
        let line = a.old[..edit.range.start].matches('\n').count() as u32;
        editor.update(cx, |s, cx| {
            s.set_selected_range(edit.range.clone(), cx);
            s.replace(edit.text.clone(), window, cx);
            let at = gpui_kit::component::input::Position::new(line, 0);
            s.set_cursor_position(at, window, cx);
            s.focus(window, cx);
        });
        self.info_notice = format!(
            "Applied to {}. Undo in the editor takes it back.",
            self.shown_name(&a.path)
        );
    }

    pub(crate) fn view_code_apply(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let a = self.code_apply.as_ref()?;
        let theme = cx.theme().clone();
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&a.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        this.code_apply = None;
                        cx.notify();
                    }
                    "enter" => this.confirm_apply(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .child(format!("Apply to {}?", self.shown_name(&a.path))),
                    )
                    .child(
                        Button::new("apply-cancel")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.code_apply = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("apply-confirm")
                            .small()
                            .primary()
                            .label("Apply")
                            .on_click(cx.listener(|this, _, w, cx| this.confirm_apply(w, cx))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Diff::new(&a.view).soft_wrap(true).size_full()),
            )
            .into_any_element();
        Some(over_everything(
            "code-apply-overlay",
            content,
            window,
            cx,
            |this, _| this.code_apply = None,
        ))
    }

    /// Puts text from the chat in the message box as a quote, to write something about.
    pub(super) fn quote(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.add_to_draft(&quoted(text), window, cx);
    }

    /// Puts a paragraph in the message box, below what is there.
    pub(super) fn add_to_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.chat_input.update(cx, |s, cx| {
            let draft = s.value().to_string();
            let draft = draft.trim_end();
            let gap = if draft.is_empty() { "" } else { "\n\n" };
            let value = format!("{draft}{gap}{text}\n\n");
            let end = value.len();
            s.set_value(value, window, cx);
            s.set_selected_range(end..end, cx);
            s.focus(window, cx);
        });
    }

    /// Asks the agent of this chat what the selected text means. Waits for a running reply.
    pub(super) fn explain(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.send_text(format!("Explain this:\n\n{}", quoted(text)), window, cx);
    }

    /// Sends `text` in the shown chat and leaves the draft alone.
    fn send_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.run_here().is_some() {
            self.info_notice = "Wait until this reply is done.".into();
            cx.notify();
            return;
        }
        self.dispatch(self.current, text, &[], window, cx);
    }

    /// The command that runs this chat's tests: the one the user gave before, or a guess.
    fn test_command(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        if self.remote.is_some() || self.server_of(self.current).is_some() {
            return None;
        }
        let dir = self.shown_chat_dir();
        match &self.test_commands {
            Some((d, command)) if *d == dir => command.clone(),
            _ => {
                self.test_commands = Some((dir.clone(), None));
                let given = self
                    .db
                    .get_setting(&super::proof_view::check_key(&dir))
                    .ok()
                    .flatten();
                cx.spawn_in(window, async move |this, cx| {
                    let folder = dir.clone();
                    let command = match given {
                        Some(c) => c,
                        None => bridge::run(async move {
                            tokio::task::spawn_blocking(move || attempts::guess_check(&folder))
                                .await
                                .unwrap_or_default()
                        })
                        .await
                        .unwrap_or_default(),
                    };
                    this.update(cx, |this, cx| {
                        let command = Some(command).filter(|c| !c.trim().is_empty());
                        this.test_commands = Some((dir, command));
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
                None
            }
        }
    }

    /// What there is to do next, after a reply that changed files or was stopped.
    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Next> {
        let id = self.current?;
        if self.run_here().is_some()
            || self.editing.is_some()
            || self.planning
            || self.approvals.contains_key(&id)
        {
            return None;
        }
        let last = self
            .messages
            .iter()
            .rev()
            .find(|m| !matches!(m.role, Role::Tool | Role::Note))?;
        if last.role != Role::Assistant {
            return None;
        }
        let stopped = super::chat::was_stopped(&last.content);
        let changed = self.shown_changes().iter().any(|c| !c.reverted);
        let plan = self.waiting_plan().is_some();
        if !stopped && !changed && !plan {
            return None;
        }
        Some(Next {
            stopped,
            plan,
            changed,
            test: changed.then(|| self.test_command(window, cx)).flatten(),
        })
    }

    /// The same as `next_steps`, for a list.
    pub(super) fn next_step_picks(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Pick> {
        let Some(next) = self.next(window, cx) else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        if next.plan {
            rows.push(Pick::new(IconName::Play, "Run the plan", |this, w, cx| {
                this.run_plan(w, cx)
            }));
            rows.push(Pick::new(
                IconName::Pencil,
                "Change the plan first",
                |this, w, cx| this.edit_plan(w, cx),
            ));
        }
        if next.stopped {
            rows.push(Pick::new(IconName::Play, "Continue", |this, w, cx| {
                this.send_text(CONTINUE.into(), w, cx)
            }));
        }
        if let Some(command) = next.test {
            let label = format!("Run tests: {command}");
            rows.push(Pick::new(
                IconName::FlaskConical,
                label,
                move |this, w, cx| this.run_call_again(command.clone(), w, cx),
            ));
        }
        if next.changed {
            rows.push(Pick::new(
                IconName::FileDiff,
                "Review changes",
                |this, w, cx| this.review_changes(w, cx),
            ));
            if self.git.is_some() {
                rows.push(Pick::new(
                    IconName::GitCommitHorizontal,
                    "Commit…",
                    |this, w, cx| this.show_source_control(w, cx),
                ));
            }
        }
        rows
    }

    /// The buttons for what to do next.
    pub(super) fn next_steps(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Next {
            stopped,
            plan,
            changed,
            test,
        } = self.next(window, cx)?;
        let step = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id)
                .xsmall()
                .outline()
                .icon(Icon::new(icon))
                .label(label)
        };
        let mut row = div().flex().flex_wrap().items_center().gap_1p5();
        if plan {
            row = row
                .child(
                    step("next-run-plan", IconName::Play, "Run plan")
                        .tooltip("Switches this chat to Edit and carries the plan out")
                        .on_click(cx.listener(|this, _, w, cx| this.run_plan(w, cx))),
                )
                .child(
                    step("next-edit-plan", IconName::Pencil, "Edit plan")
                        .tooltip("Change it in the message box before it runs")
                        .on_click(cx.listener(|this, _, w, cx| this.edit_plan(w, cx))),
                );
        }
        if stopped {
            row = row.child(step("next-continue", IconName::Play, "Continue").on_click(
                cx.listener(|this, _, window, cx| this.send_text(CONTINUE.into(), window, cx)),
            ));
        }
        if let Some(command) = test {
            let tip = format!("Runs {command} in a terminal");
            row = row.child(
                step("next-test", IconName::FlaskConical, "Run tests")
                    .tooltip(tip)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_call_again(command.clone(), window, cx)
                    })),
            );
        }
        if changed {
            row = row.child(
                step("next-review", IconName::FileDiff, "Review changes")
                    .on_click(cx.listener(|this, _, window, cx| this.review_changes(window, cx))),
            );
            if self.git.is_some() {
                row = row.child(
                    step("next-commit", IconName::GitCommitHorizontal, "Commit…")
                        .tooltip("Opens Source Control")
                        .on_click(cx.listener(|this, _, w, cx| this.show_source_control(w, cx))),
                );
            }
        }
        Some(row.into_any_element())
    }

    /// Shows everything the last reply changed, side by side.
    fn review_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Vec<Reviewed> = self
            .shown_changes()
            .iter()
            .filter_map(|c| Reviewed::of(c, self.shown_name(&c.path)))
            .collect();
        let local = self.remote.is_none();
        cx.spawn_in(window, async move |this, cx| {
            let patch = cx
                .background_spawn(async move {
                    review_patch(&rows, |p| {
                        local.then(|| std::fs::read_to_string(p).ok()).flatten()
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                let title = "What the agent changed".to_string();
                let parts = Default::default();
                this.scm_diff = Some(ScmDiff::new(title, false, patch, parts, true, cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl super::chat_log::ChatLog {
    /// The buttons for text the user selected in the log.
    pub(super) fn selection_bar(
        &self,
        text: String,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let text = SharedString::from(text);
        type Act = fn(&mut Workbench, &str, &mut Window, &mut Context<Workbench>);
        // Pressing the mouse anywhere clears the selection, and the bar with it, so its buttons
        // work on the press and not on the click.
        let button = |id: &'static str, icon: IconName, label: &'static str, act: Act| {
            let text = text.clone();
            let face = Button::new(id)
                .xsmall()
                .ghost()
                .icon(Icon::new(icon))
                .label(label);
            div().child(face).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.wb.update(cx, |wb, cx| act(wb, &text, window, cx)).ok();
                    this.rows.clear_selection(cx);
                }),
            )
        };
        let bar = div()
            .occlude()
            .flex()
            .items_center()
            .gap_1()
            .p_1()
            .corners_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_md()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(button(
                "sel-quote",
                IconName::Quote,
                "Quote",
                Workbench::quote,
            ))
            .children((!busy).then(|| {
                button(
                    "sel-explain",
                    IconName::Sparkles,
                    "Explain",
                    Workbench::explain,
                )
            }))
            .child(button("sel-copy", IconName::Copy, "Copy", |_, t, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(t.to_string()));
            }));
        div()
            .absolute()
            .bottom_2()
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(bar)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(diff: &[&str], hunks: Vec<(agents::Hunk, bool)>) -> ChangeRow {
        ChangeRow {
            path: "/w/a.rs".into(),
            original: None,
            created: false,
            diff: diff.iter().map(|l| l.to_string()).collect(),
            hunks,
            show_diff: None,
            reverted: false,
            restored: false,
            found: None,
        }
    }

    #[core::prelude::v1::test]
    fn quotes_every_line() {
        assert_eq!(quoted("a\n\nb \n"), "> a\n>\n> b");
    }

    #[core::prelude::v1::test]
    fn picks_the_named_file_the_block_fits() {
        let dir = std::env::temp_dir().join(format!("sennit-fits-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("notes.md"), "# Tea\n").unwrap();
        std::fs::write(dir.join("sub/menu.py"), "def menu():\n    return 1\n").unwrap();
        let pick = |code: &str| {
            let named = ["notes.md".to_string(), "menu.py".to_string()];
            fitting_file(&named, None, std::slice::from_ref(&dir), code, "python")
        };
        let menu = Some(dir.join("sub/menu.py"));
        assert_eq!(pick("def menu():\n    x = 2\n    return 1"), menu);
        assert_eq!(pick("def menu():\n    return 1"), menu);
        assert_eq!(pick("SELECT 1;"), Some(dir.join("notes.md")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[core::prelude::v1::test]
    fn a_review_has_the_line_numbers_of_the_file() {
        let hunk = |lines: &[&str]| agents::Hunk {
            lines: lines.iter().map(|l| l.to_string()).collect(),
        };
        let hunks = vec![
            (hunk(&[" two", "+new"]), false),
            (hunk(&["-undone"]), true),
            (hunk(&["-old", "+five"]), false),
        ];
        let file = "one\ntwo\nnew\nfour\nfive\n";
        let patch = review_patch(
            &[Reviewed::of(&row(&[], hunks), "a.rs".into()).unwrap()],
            |_| Some(file.into()),
        );
        assert_eq!(
            patch,
            "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -2,1 +2,2 @@\n two\n+new\n\
             @@ -4,1 +5,1 @@\n-old\n+five\n"
        );
        assert_eq!(DiffFile::parse(&patch).map(|f| f.len()).unwrap_or(0), 1);
    }
}
