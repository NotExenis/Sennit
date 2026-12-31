//! The whole chat without a mouse: reading it message by message with everything that can be
//! done with one, going to another chat, and answering the agent. Lists open in the palette.
use super::chat::Approval;
use super::chat_log::{items, ChatLog, Item};
use super::chat_marks::first_words;
use super::chat_rename::Part;
use super::palette::Pick;
use super::{file_versions, Status, Workbench};
use crate::apply_code;
use crate::reply_links;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Escape, MoveDown, MoveUp};
use gpui_kit::component::*;
use gpui_kit::*;
use std::ops::Range;
use store::{Message, Role};

actions!(
    chat_keys,
    [
        ReadChat,
        GoToChat,
        SearchChats,
        ChatOptions,
        AnswerAgent,
        StopReply,
        PickAccount,
        PickModel,
        PickEffort,
        ChangedFiles
    ]
);

/// How much of the view one press moves through a long message.
const PAGE: f32 = 0.8;
/// Space kept above and below a message that is gone to.
const MARGIN: f32 = 16.;
/// Most files and code blocks of a reply that are listed.
const MAX_PARTS: usize = 30;

/// Reading with the keyboard: which message is in hand.
pub(super) struct Reader {
    pub at: Option<i64>,
    handle: FocusHandle,
    /// Draw the log again when the keyboard comes and goes.
    _focus: Vec<Subscription>,
}

impl Reader {
    pub(super) fn new(cx: &mut Context<ChatLog>) -> Self {
        Self {
            at: None,
            handle: cx.focus_handle(),
            _focus: Vec::new(),
        }
    }

    /// The message in hand, while the keyboard is in the log.
    pub(super) fn shown(&self, window: &Window) -> Option<i64> {
        self.at.filter(|_| self.handle.is_focused(window))
    }
}

/// What can be stopped at while reading: the first message of each, and all of them.
fn stops(messages: &[Message], show_tools: bool) -> Vec<(i64, Range<usize>)> {
    items(messages, show_tools)
        .into_iter()
        .filter_map(|item| {
            let range = match item {
                Item::Message(i) => i..i + 1,
                Item::Calls(range) => range,
            };
            let first = &messages[range.start];
            (first.role != Role::Note).then_some((first.id, range))
        })
        .collect()
}

/// What pressing up or down does.
#[derive(Debug, PartialEq)]
enum Move {
    /// To another message, by its place.
    To(usize),
    /// On through a message that is longer than the view: the new top of the view.
    Scroll(f32),
    /// Below the last message.
    Out,
    Stay,
}

/// `at`: the place in hand of `count`; `row`: where it is drawn, if known; `view`: what is
/// visible of the log.
fn step(
    count: usize,
    at: Option<usize>,
    row: Option<Range<f32>>,
    view: Range<f32>,
    up: bool,
) -> Move {
    let Some(at) = at else {
        return count.checked_sub(1).map_or(Move::Stay, Move::To);
    };
    let page = (view.end - view.start) * PAGE;
    if let Some(row) = row.filter(|r| r.start < view.end && r.end > view.start) {
        let above = view.start - (row.start - MARGIN);
        let below = row.end + MARGIN - view.end;
        if up && above > MARGIN {
            return Move::Scroll(view.start - above.min(page));
        }
        if !up && below > MARGIN {
            return Move::Scroll(view.start + below.min(page));
        }
    }
    match (up, at) {
        (true, 0) => Move::Stay,
        (true, at) => Move::To(at - 1),
        (false, at) if at + 1 < count => Move::To(at + 1),
        (false, _) => Move::Out,
    }
}

/// Where the view goes to show `row`: nowhere if it is visible, to the nearest edge if it fits,
/// else to its start.
fn bring(row: Range<f32>, view: Range<f32>) -> Option<f32> {
    if row.start >= view.start && row.end <= view.end {
        return None;
    }
    let fits = row.end - row.start + 2. * MARGIN <= view.end - view.start;
    if fits && row.end > view.end {
        Some(row.end + MARGIN - (view.end - view.start))
    } else {
        Some(row.start - MARGIN)
    }
}

/// Where reading starts in the middle of a chat: at the message that was in hand if it is still
/// visible, else at the last one that begins in view.
fn on_screen(
    rows: impl Iterator<Item = (i64, Option<Range<f32>>)>,
    hand: Option<i64>,
    view: Range<f32>,
) -> Option<i64> {
    let seen: Vec<(i64, Range<f32>)> = rows
        .filter_map(|(id, row)| Some((id, row?)))
        .filter(|(_, row)| row.start < view.end && row.end > view.start)
        .collect();
    let hand = seen.iter().find(|(id, _)| Some(*id) == hand);
    let begins = || seen.iter().rfind(|(_, row)| row.start >= view.start);
    let found = hand.or_else(begins).or(seen.last());
    found.map(|(id, _)| *id)
}

/// The reply that can be asked for again: the last thing said, if the agent said it.
pub(super) fn redoable(messages: &[Message]) -> Option<i64> {
    messages
        .iter()
        .rev()
        .find(|m| m.role != Role::Tool && !file_versions::is_note(m))
        .filter(|m| m.role == Role::Assistant)
        .map(|m| m.id)
}

impl ChatLog {
    /// Takes the keyboard, at the message that was searched for, else at one that is visible.
    fn start_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reader._focus.is_empty() {
            let handle = self.reader.handle.clone();
            self.reader._focus = vec![
                cx.on_focus(&handle, window, |_, _, cx| cx.notify()),
                cx.on_blur(&handle, window, |_, _, cx| cx.notify()),
            ];
        }
        window.focus(&self.reader.handle.clone(), cx);
        let stops = self.stops(cx);
        let known = |id: &i64| stops.iter().any(|(stop, _)| stop == id);
        let marked = self.finder.marked().filter(known);
        // At the end of the chat what was said last is of interest, not where one was before.
        let id = marked.or_else(|| {
            let last = stops.last().map(|(id, _)| *id);
            if self.follow.on {
                return last;
            }
            let rows = stops.iter().map(|(id, _)| (*id, self.row(*id)));
            on_screen(rows, self.reader.at, self.view()).or(last)
        });
        if let Some(id) = id {
            self.take_in_hand(id, cx);
        }
        cx.notify();
    }

    fn stops(&self, cx: &App) -> Vec<(i64, Range<usize>)> {
        self.wb.upgrade().map_or_else(Vec::new, |wb| {
            let wb = wb.read(cx);
            stops(&wb.messages, wb.settings.bool("show_tool_calls"))
        })
    }

    fn view(&self) -> Range<f32> {
        let top = -self.scroll.offset().y.as_f32();
        top..top + self.scroll.bounds().size.height.as_f32()
    }

    fn row(&self, id: i64) -> Option<Range<f32>> {
        let top = self.rows.top_of(id)?;
        Some(top..top + self.rows.height_of(id)?)
    }

    fn scroll_to(&mut self, top: f32, cx: &mut Context<Self>) {
        let top = top.clamp(0., self.scroll.max_offset().y.as_f32());
        self.follow.on = false;
        self.scroll.set_offset(point(px(0.), px(-top)));
        self.follow.laid_out(top);
        cx.notify();
    }

    fn take_in_hand(&mut self, id: i64, cx: &mut Context<Self>) {
        self.reader.at = Some(id);
        self.finder.own = None;
        match self.row(id) {
            Some(row) => {
                if let Some(top) = bring(row, self.view()) {
                    self.scroll_to(top, cx);
                }
            }
            // Not loaded or measured yet.
            None => self.bring_message(id, cx),
        }
        cx.notify();
    }

    fn read_on(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let stops = self.stops(cx);
        let at = stops.iter().position(|(id, _)| Some(*id) == self.reader.at);
        let row = at.and_then(|i| self.row(stops[i].0));
        match step(stops.len(), at, row, self.view(), up) {
            Move::To(i) => self.take_in_hand(stops[i].0, cx),
            Move::Scroll(top) => self.scroll_to(top, cx),
            Move::Out => {
                self.go_to_end(cx);
                self.back_to_writing(window, cx);
            }
            Move::Stay => {}
        }
    }

    fn back_to_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wb
            .update(cx, |wb, cx| {
                wb.chat_input.update(cx, |s, cx| s.focus(window, cx));
            })
            .ok();
    }

    fn reading_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &ev.keystroke.modifiers;
        if keys.control || keys.alt || keys.platform || keys.function {
            return;
        }
        let stops = self.stops(cx);
        let hand = stops.iter().find(|(id, _)| Some(*id) == self.reader.at);
        let hand = hand.cloned();
        let page = (self.view().end - self.view().start) * PAGE;
        let top = self.view().start;
        match ev.keystroke.key.as_str() {
            "up" | "k" => self.read_on(true, window, cx),
            "down" | "j" => self.read_on(false, window, cx),
            "pageup" => self.scroll_to(top - page, cx),
            "pagedown" | "space" => self.scroll_to(top + page, cx),
            "home" => {
                if let Some((id, _)) = stops.first() {
                    self.take_in_hand(*id, cx);
                }
            }
            "end" => {
                if let Some((id, _)) = stops.last() {
                    self.reader.at = Some(*id);
                    self.go_to_end(cx);
                }
            }
            "escape" | "i" => self.back_to_writing(window, cx),
            key => {
                let Some((id, range)) = hand else {
                    return;
                };
                if !self.message_key(key, id, range, window, cx) {
                    return;
                }
            }
        }
        cx.stop_propagation();
    }

    /// A key for the message in hand. False if it does nothing.
    fn message_key(
        &mut self,
        key: &str,
        id: i64,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(wb) = self.wb.upgrade() else {
            return false;
        };
        let Some(m) = wb.read(cx).messages.get(range.start).cloned() else {
            return false;
        };
        let said = matches!(m.role, Role::User | Role::Assistant);
        if !said {
            if !matches!(key, "enter" | "o") {
                return false;
            }
            let calls = wb.read(cx).messages.get(range).unwrap_or_default().to_vec();
            self.open_calls(&calls, cx);
            return true;
        }
        if matches!(key, "left" | "right") {
            let now = wb.update(cx, |wb, cx| wb.other_version(id, key == "left", cx));
            if now.is_some() {
                self.reader.at = now;
                cx.notify();
            }
            return true;
        }
        wb.update(cx, |wb, cx| {
            match key {
                "enter" => wb.message_menu(id, window, cx),
                "c" => cx.write_to_clipboard(ClipboardItem::new_string(m.content.clone())),
                "q" => wb.quote(&m.content, window, cx),
                "b" => wb.toggle_bookmark(id, cx),
                "e" => wb.edit_message(id, window, cx),
                "n" if wb.shown_parent().is_none() => wb.branch_from(id, window, cx),
                "s" if m.role == Role::Assistant && wb.shown_parent().is_none() => {
                    wb.ask_second_opinion(id, window, cx)
                }
                "f" if wb.can_put_back(&m) => wb.ask_put_back(id, window, cx),
                "r" if redoable(&wb.messages) == Some(id) => wb.regenerate(window, cx),
                _ => return false,
            }
            true
        })
    }

    /// Takes the keys while reading. Without a size: were the log itself focusable, a click in it
    /// would take the keyboard away from the message box.
    pub(super) fn reading_element(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .size_0()
            .track_focus(&self.reader.handle)
            .on_key_down(cx.listener(|this, ev, window, cx| this.reading_key(ev, window, cx)))
    }

    /// Which keys there are, while reading.
    pub(super) fn reading_hint(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        self.reader.shown(window)?;
        let theme = cx.theme();
        let text = "↑ ↓ to move, Enter for what you can do, Esc to write";
        Some(
            div()
                .flex_none()
                .px_4()
                .py_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element(),
        )
    }
}

impl Workbench {
    fn read_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = super::Screen::Workbench;
        self.show_chat_pane();
        cx.notify();
        if self.messages.is_empty() {
            self.chat_input.update(cx, |s, cx| s.focus(window, cx));
            return;
        }
        // Later: the log reads the workbench for it.
        let log = self.chat_log.downgrade();
        window.defer(cx, move |window, cx| {
            log.update(cx, |log, cx| {
                if log.reader.handle.is_focused(window) {
                    log.back_to_writing(window, cx);
                } else {
                    log.start_reading(window, cx);
                }
            })
            .ok();
        });
    }

    /// Lists everything that can be done with a message.
    fn message_menu(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.messages.iter().find(|m| m.id == id).cloned() else {
            return;
        };
        let (mine, main) = (m.role == Role::User, self.shown_parent().is_none());
        let idle = self.run_here().is_none() && main;
        let last = redoable(&self.messages) == Some(id);
        let mut rows = Vec::new();
        if idle && last {
            rows.extend(self.next_step_picks(window, cx));
        }
        if !mine {
            rows.extend(reply_picks(&m.content));
        }
        let text = m.content.clone();
        rows.push(Pick::new(IconName::Copy, "Copy (C)", move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
        }));
        let text = m.content.clone();
        if main {
            rows.push(Pick::new(
                IconName::Quote,
                "Quote in your message (Q)",
                move |this, w, cx| this.quote(&text, w, cx),
            ));
        }
        if idle && mine {
            rows.push(Pick::new(
                IconName::Pencil,
                "Edit and send again (E)",
                move |this, w, cx| this.edit_message(id, w, cx),
            ));
        }
        if idle && last {
            rows.push(Pick::new(
                IconName::RefreshCw,
                "Regenerate, with the account picked now (R)",
                |this, w, cx| this.regenerate(w, cx),
            ));
        }
        rows.push(Pick::new(
            IconName::Bookmark,
            if m.bookmarked {
                "Remove the bookmark (B)"
            } else {
                "Bookmark (B)"
            },
            move |this, _, cx| this.toggle_bookmark(id, cx),
        ));
        if main {
            let label = if mine {
                "New chat from before this message (N)"
            } else {
                "New chat from here (N)"
            };
            rows.push(Pick::new(IconName::GitBranch, label, move |this, w, cx| {
                this.branch_from(id, w, cx)
            }));
        }
        if main && !mine {
            rows.push(Pick::new(
                IconName::Users,
                "Second opinion from another account… (S)",
                move |this, w, cx| this.ask_second_opinion(id, w, cx),
            ));
        }
        if idle && self.can_put_back(&m) {
            let label = if mine {
                "Put files back to before this message… (F)"
            } else {
                "Put files back to after this reply… (F)"
            };
            rows.push(Pick::new(IconName::RotateCcw, label, move |this, w, cx| {
                this.ask_put_back(id, w, cx)
            }));
        }
        if idle {
            let (back, on) = self.versions_beside(id);
            for (to, icon, label) in [
                (back, IconName::ChevronLeft, "Earlier version (←)"),
                (on, IconName::ChevronRight, "Later version (→)"),
            ] {
                if let Some(to) = to {
                    rows.push(Pick::new(icon, label, move |this, _, cx| {
                        this.show_version(to, cx)
                    }));
                }
            }
        }
        let title = format!("“{}”", first_words(&m.content, 50));
        self.open_picks(title, rows, window, cx);
    }

    /// Lists the chats of all projects; picking one opens it.
    fn go_to_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut chats = self.db.list_chats().unwrap_or_default();
        chats.retain(|c| c.parent.is_none());
        chats.sort_by_key(|c| (c.archived, !c.pinned));
        let project = self.project();
        let now = crate::usage::now();
        let mut rows = vec![Pick::new(
            IconName::Search,
            "Search in what was said…",
            |this, w, cx| this.search_chats(w, cx),
        )];
        rows.extend(chats.into_iter().map(|c| {
            let elsewhere = c
                .folder
                .as_deref()
                .filter(|f| project.as_deref() != Some(*f));
            let mut label = first_words(&c.title, 44);
            for part in [
                elsewhere.map(super::project::label),
                Some(super::chat_marks::shown_tags(&c.tags)).filter(|t| !t.is_empty()),
                Some(crate::chat_times::short(c.updated_at, now)),
            ]
            .into_iter()
            .flatten()
            {
                label.push_str(&format!(" · {part}"));
            }
            let icon = match (c.archived, c.pinned) {
                (true, _) => IconName::Archive,
                (_, true) => IconName::Pin,
                _ => IconName::MessageSquare,
            };
            let id = c.id;
            Pick::new(icon, label, move |this, w, cx| {
                this.select_chat(id, w, cx);
                this.chat_input.update(cx, |s, cx| s.focus(w, cx));
            })
            .keywords([c.title])
            .checked(self.current == Some(id))
        }));
        self.open_picks("Go to a chat…", rows, window, cx);
    }

    fn search_chats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_sidebar(super::SidebarMode::Chats, cx);
        self.search_input.update(cx, |s, cx| {
            let all = 0..s.value().len();
            s.focus(window, cx);
            s.set_selections(vec![(all, false)], cx);
        });
    }

    /// The chat to open with Enter in the search box: the one picked with the arrows, or the
    /// first one found.
    pub(super) fn open_listed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.listed_ids();
        let picked = self.list_at.filter(|id| ids.contains(id));
        let first = || ids.first().copied().filter(|_| self.is_looking());
        if let Some(id) = picked.or_else(first) {
            self.list_at = None;
            self.open_found_chat(id, window, cx);
            self.chat_input.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    fn step_listed(&mut self, up: bool, cx: &mut Context<Self>) {
        let ids = self.listed_ids();
        let at = ids.iter().position(|id| Some(*id) == self.list_at);
        let next = match at {
            Some(i) if up => i.checked_sub(1),
            Some(i) => Some((i + 1).min(ids.len().saturating_sub(1))),
            None if up => None,
            None => Some(0),
        };
        self.list_at = next.and_then(|i| ids.get(i).copied());
        self.list_reveal = self.list_at;
        cx.notify();
    }

    /// The search box of the chat list, with the arrow keys going through the list below it.
    pub(super) fn with_list_keys(&self, search: Div, cx: &mut Context<Self>) -> Div {
        search
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.step_listed(true, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.step_listed(false, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                this.list_at = None;
                if this.search_input.read(cx).value().is_empty() {
                    this.show_chat_pane();
                    this.chat_input.update(cx, |s, cx| s.focus(window, cx));
                } else {
                    this.search_input
                        .update(cx, |s, cx| s.set_value("", window, cx));
                    this.refresh_chats(cx);
                }
                cx.notify();
                cx.stop_propagation();
            }))
    }

    /// Lists what can be done with the chat on screen, and with messages that wait in it.
    fn chat_options_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.current else {
            self.info_notice = "Nothing was said in this chat yet.".into();
            cx.notify();
            return;
        };
        let mut rows = Vec::new();
        let queued = self.queued.iter().enumerate();
        for (i, q) in queued.filter(|(_, q)| q.chat_id == id) {
            let words = first_words(&q.text, 40);
            // The queue can move on while the list is open.
            let text = q.text.clone();
            let still = move |this: &Self| {
                let q = this.queued.get(i);
                q.is_some_and(|q| q.chat_id == id && q.text == text)
            };
            let (now, edit, drop) = (still.clone(), still.clone(), still);
            rows.push(Pick::new(
                IconName::ArrowUp,
                format!("Send now: “{words}”"),
                move |this, w, cx| {
                    if now(this) {
                        this.steer_queued(i, w, cx)
                    }
                },
            ));
            rows.push(Pick::new(
                IconName::Pencil,
                format!("Edit: “{words}”"),
                move |this, w, cx| {
                    if edit(this) {
                        this.edit_queued(i, w, cx);
                        this.chat_input.update(cx, |s, cx| s.focus(w, cx));
                    }
                },
            ));
            rows.push(Pick::new(
                IconName::X,
                format!("Do not send: “{words}”"),
                move |this, _, cx| {
                    if drop(this) {
                        this.drop_queued(i, cx)
                    }
                },
            ));
        }
        let main = self.shown_parent().is_none();
        let listed = self.listed_chat(id);
        if let Some(chat) = listed.filter(|_| main) {
            let (icon, label) = match chat.pinned {
                true => (IconName::PinOff, "Unpin"),
                false => (IconName::Pin, "Pin to the top of the list"),
            };
            rows.push(Pick::new(icon, label, move |this, _, cx| {
                this.toggle_pin(id, cx)
            }));
            rows.push(Pick::new(IconName::Tag, "Tags…", move |this, w, cx| {
                this.edit_in_list(id, Part::Tags, w, cx)
            }));
            let (icon, label) = match chat.archived {
                true => (IconName::ArchiveRestore, "Take out of the archive"),
                false => (IconName::Archive, "Archive"),
            };
            rows.push(Pick::new(icon, label, move |this, w, cx| {
                this.toggle_archived(id, w, cx)
            }));
        }
        rows.push(Pick::new(
            IconName::Pencil,
            "Rename…",
            move |this, w, cx| this.edit_in_list(id, Part::Name, w, cx),
        ));
        rows.push(Pick::new(
            IconName::Download,
            "Export as Markdown…",
            |this, w, cx| this.export_chat(w, cx),
        ));
        self.open_picks("This chat…", rows, window, cx);
    }

    /// Edits the name or tags of a chat in its row, after making sure the row is there.
    fn edit_in_list(&mut self, id: i64, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        self.show_sidebar(super::SidebarMode::Chats, cx);
        self.search_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.refresh_chats(cx);
        let main = self.sub_parents.get(&id).copied();
        if let Some(main) = main {
            self.open_groups.insert(main);
        }
        if let Some(chat) = self.listed_chat(main.unwrap_or(id)) {
            self.archive_shown = chat.archived;
            let project = self.project();
            self.all_chats |= !super::project::listed(chat.folder.as_deref(), project.as_deref());
        }
        self.list_reveal = Some(id);
        self.begin_chat_edit(id, part, window, cx);
    }

    /// Lists the answers to what the agent asks, or to what it was refused.
    fn answer_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((title, rows)) = self.answers() {
            self.open_picks(title, rows, window, cx);
            return;
        }
        let waiting = self.runs.iter().find(|(_, r)| !r.questions.is_empty());
        let waiting = waiting.map(|(id, _)| *id);
        match waiting.or_else(|| self.approvals.keys().next().copied()) {
            // In another chat: go there first, so it is clear what is answered.
            Some(chat) if Some(chat) != self.current => {
                self.select_chat(chat, window, cx);
                if let Some((title, rows)) = self.answers() {
                    self.open_picks(title, rows, window, cx);
                }
            }
            _ => self.info_notice = "No agent is waiting for an answer.".into(),
        }
        cx.notify();
    }

    fn answers(&self) -> Option<(String, Vec<Pick>)> {
        if let Some(run) = self.run_here() {
            if let Some(choices) = self.choice_picks(run) {
                return Some(choices);
            }
            if let Some(q) = run.questions.first() {
                let reads = run.setup.mode.only_reads();
                let server = self.on_server(self.current, run.account.provider);
                let first = server.is_none() && self.settings.first_command_pending(run.account.id);
                let asked = q.id.clone();
                let rows = approval_picks(
                    &q.call.detail,
                    "Allow",
                    Offer {
                        removal: q.call.is_removal(),
                        always: !reads
                            && !q.protected
                            && self.can_allow_always(&q.call, server.as_deref()),
                        everything: (!reads && !q.protected)
                            .then(|| self.everything_label(first, server.as_deref()).0),
                    },
                    move |this, choice, w, cx| {
                        if this.is_asked(&asked, cx) {
                            this.answer_question(choice, w, cx);
                        }
                    },
                );
                let title = super::chat::question_title(
                    &q.call,
                    &run.account.name,
                    first,
                    server.as_deref(),
                );
                return Some((title, rows));
            }
            if !run.waiting {
                return None;
            }
        }
        let p = self.approvals.get(&self.current?)?;
        let server = self.on_server(self.current, p.account.provider);
        let first = server.is_none() && self.settings.first_command_pending(p.account.id);
        let details: Vec<&str> = p.denials.iter().map(|d| d.detail.as_str()).collect();
        let asked = p.denials.clone();
        let act = move |this: &mut Self, choice, w: &mut Window, cx: &mut Context<Self>| {
            let now = this.current.and_then(|id| this.approvals.get(&id));
            if now.is_some_and(|p| p.denials == asked) {
                this.answer_approval(choice, w, cx);
            } else {
                this.info_notice = "That is not asked any more.".into();
                cx.notify();
            }
        };
        let title = super::chat::refused_title(p, first);
        if p.protected {
            let no = Pick::new(IconName::X, "Dismiss", move |this, w, cx| {
                act(this, Approval::Deny, w, cx)
            });
            return Some((title, vec![no]));
        }
        let some = |test: &dyn Fn(&agents::Denial) -> bool| p.denials.iter().any(test);
        let reads = self.mode_of(self.current).only_reads();
        let offer = Offer {
            removal: some(&|d| d.is_removal()),
            always: !reads
                && some(&|d| !d.is_removal() && self.can_allow_always(d, server.as_deref())),
            everything: (!reads && some(&|d| !d.is_removal()))
                .then(|| self.everything_label(first, server.as_deref()).0),
        };
        Some((
            title,
            approval_picks(&details.join(" ; "), "Allow once", offer, act),
        ))
    }

    /// Whether the question a list was opened for is still the one to answer. Says so if not.
    pub(super) fn is_asked(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let now = self.run_here().and_then(|r| r.questions.first());
        let same = now.is_some_and(|q| q.id == id);
        if !same {
            self.info_notice = "That is not asked any more.".into();
            cx.notify();
        }
        same
    }

    fn stop_reply(&mut self, cx: &mut Context<Self>) {
        if self.run_here().is_some() {
            self.stop(cx);
        } else {
            self.info_notice = "No reply is running in this chat.".into();
            cx.notify();
        }
    }

    fn account_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ready = self.accounts.iter().filter(|r| r.status == Status::Ready);
        let rows: Vec<Pick> = ready
            .map(|r| {
                let id = r.account.id;
                Pick::new(
                    IconName::User,
                    r.account.name.clone(),
                    move |this, _, cx| this.pick_account(id, cx),
                )
                .checked(self.selected == Some(id))
            })
            .collect();
        if rows.is_empty() {
            self.info_notice = "No account is signed in.".into();
            cx.notify();
            return;
        }
        self.open_picks("Account for this chat…", rows, window, cx);
    }

    fn picked_provider(&self) -> Option<store::Provider> {
        let row = self
            .accounts
            .iter()
            .find(|r| Some(r.account.id) == self.selected && r.status == Status::Ready)?;
        Some(row.account.provider)
    }

    fn model_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.picked_provider() {
            Some(p) => self.open_model_picker(p, window, cx),
            None => self.account_menu(window, cx),
        }
    }

    fn effort_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.picked_provider() else {
            self.account_menu(window, cx);
            return;
        };
        let levels = super::models::efforts(p);
        if levels.is_empty() {
            self.info_notice = "This account has no effort level to choose.".into();
            cx.notify();
            return;
        }
        let now = self.choice_for(self.current, p).effort;
        let all = std::iter::once(None).chain(levels.iter().map(|l| Some(*l)));
        let rows = all
            .map(|level| {
                Pick::new(
                    IconName::Brain,
                    super::models::effort_label(level),
                    move |this, _, cx| this.pick_effort(p, level.map(str::to_owned), cx),
                )
                .checked(now.as_deref() == level)
            })
            .collect();
        self.open_picks("How much the model thinks…", rows, window, cx);
    }

    /// Lists the files the last reply changed.
    fn changes_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        for (i, c) in self.shown_changes().iter().enumerate() {
            if c.reverted {
                continue;
            }
            let name = self.shown_name(&c.path);
            let (open, path) = (c.path.clone(), c.path.clone());
            rows.push(Pick::new(
                IconName::File,
                format!("Open {name}"),
                move |this, w, cx| this.open_file(open.clone(), w, cx),
            ));
            rows.push(Pick::new(
                IconName::RotateCcw,
                format!("Revert {name}"),
                move |this, w, cx| {
                    // The next reply has changes of its own.
                    let same = this.shown_changes().get(i).is_some_and(|c| c.path == path);
                    if same {
                        this.revert_change(i, w, cx)
                    }
                },
            ));
        }
        if rows.is_empty() {
            self.info_notice = "The last reply changed no files.".into();
            cx.notify();
            return;
        }
        self.open_picks("Files the agent changed…", rows, window, cx);
    }
}

/// Which answers there are besides yes and no.
struct Offer {
    removal: bool,
    always: bool,
    /// How allowing all of a kind is called here, if that is offered.
    everything: Option<&'static str>,
}

/// The answers to something the agent wants to do. What deletes starts at "No", so that Enter
/// alone never allows it.
fn approval_picks(
    detail: &str,
    allow: &str,
    offer: Offer,
    act: impl Fn(&mut Workbench, Approval, &mut Window, &mut Context<Workbench>) + Clone + 'static,
) -> Vec<Pick> {
    let pick = |icon, label: String, choice| {
        let act = act.clone();
        Pick::new(icon, label, move |this, w, cx| act(this, choice, w, cx))
    };
    let what = first_words(detail, 60);
    let label = if what.is_empty() {
        allow.to_string()
    } else {
        format!("{allow}: {what}")
    };
    let mut rows = vec![pick(IconName::Check, label, Approval::Once)];
    if offer.always {
        let label = "Always allow this".to_string();
        rows.push(pick(IconName::CheckCheck, label, Approval::Always));
    }
    if let Some(label) = offer.everything.filter(|_| !offer.removal) {
        let label = format!("{label} (deleting is still asked)");
        rows.push(pick(IconName::ShieldCheck, label, Approval::Everything));
    }
    let no = pick(IconName::X, "No".into(), Approval::Deny);
    rows.insert(if offer.removal { 0 } else { rows.len() }, no);
    rows
}

/// The files a reply names and its code blocks, with what can be done with them.
fn reply_picks(content: &str) -> Vec<Pick> {
    let mut rows = Vec::new();
    for place in reply_links::places(content).into_iter().take(MAX_PARTS) {
        let name = match place.line {
            Some(line) => format!("Open {}:{line}", place.path),
            None => format!("Open {}", place.path),
        };
        rows.push(Pick::new(IconName::File, name, move |this, w, cx| {
            this.open_place(place.clone(), w, cx)
        }));
    }
    let blocks = reply_links::blocks(content);
    for (lang, code) in blocks.into_iter().take(MAX_PARTS) {
        let words = first_words(&code, 36);
        let text = code.clone();
        if apply_code::is_shell(&lang) {
            rows.push(Pick::new(
                IconName::Terminal,
                format!("Run in a terminal: {words}"),
                move |this, w, cx| this.run_call_again(apply_code::commands(&text), w, cx),
            ));
        } else {
            let named = reply_links::files_of_block(content, &code);
            rows.push(Pick::new(
                IconName::Check,
                format!("Apply to its file: {words}"),
                move |this, w, cx| {
                    this.apply_block(named.clone(), text.clone(), lang.clone(), w, cx)
                },
            ));
            let text = code.clone();
            rows.push(Pick::new(
                IconName::TextCursorInput,
                format!("Insert at the cursor: {words}"),
                move |this, w, cx| this.insert_code(&text, w, cx),
            ));
            let text = code.clone();
            rows.push(Pick::new(
                IconName::FilePlus,
                format!("Put in a new file: {words}"),
                move |this, w, cx| this.code_to_new_file(&text, w, cx),
            ));
        }
        rows.push(Pick::new(
            IconName::Copy,
            format!("Copy code: {words}"),
            move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(code.clone())),
        ));
    }
    rows
}

pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &ReadChat, w, cx| this.read_chat(w, cx)))
        .on_action(cx.listener(|this, _: &GoToChat, w, cx| this.go_to_chat(w, cx)))
        .on_action(cx.listener(|this, _: &SearchChats, w, cx| this.search_chats(w, cx)))
        .on_action(cx.listener(|this, _: &ChatOptions, w, cx| this.chat_options_menu(w, cx)))
        .on_action(cx.listener(|this, _: &AnswerAgent, w, cx| this.answer_agent(w, cx)))
        .on_action(cx.listener(|this, _: &StopReply, _, cx| this.stop_reply(cx)))
        .on_action(cx.listener(|this, _: &PickAccount, w, cx| this.account_menu(w, cx)))
        .on_action(cx.listener(|this, _: &PickModel, w, cx| this.model_menu(w, cx)))
        .on_action(cx.listener(|this, _: &PickEffort, w, cx| this.effort_menu(w, cx)))
        .on_action(cx.listener(|this, _: &ChangedFiles, w, cx| this.changes_menu(w, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_long_message_is_read_before_the_next_one() {
        let view = 100. ..600.;
        // Nothing in hand yet: the last message.
        assert_eq!(step(3, None, None, view.clone(), false), Move::To(2));
        assert_eq!(step(0, None, None, view.clone(), false), Move::Stay);
        // It goes on below the view, by more and by less than a page.
        let long = Some(120. ..2000.);
        assert_eq!(
            step(3, Some(1), long, view.clone(), false),
            Move::Scroll(500.)
        );
        let rest = Some(120. ..700.);
        assert_eq!(
            step(3, Some(1), rest, view.clone(), false),
            Move::Scroll(216.)
        );
        // Upwards its start is above the view.
        let up = Some(-900. ..300.);
        assert_eq!(
            step(3, Some(1), up, view.clone(), true),
            Move::Scroll(-300.)
        );
        // All of it was seen.
        let seen = Some(120. ..300.);
        assert_eq!(
            step(3, Some(1), seen.clone(), view.clone(), false),
            Move::To(2)
        );
        assert_eq!(
            step(3, Some(1), seen.clone(), view.clone(), true),
            Move::To(0)
        );
        assert_eq!(
            step(3, Some(2), seen.clone(), view.clone(), false),
            Move::Out
        );
        assert_eq!(step(3, Some(0), seen, view.clone(), true), Move::Stay);
        // Scrolled away from it with the mouse: just the next one.
        let gone = Some(5000. ..9000.);
        assert_eq!(step(3, Some(1), gone, view, false), Move::To(2));
    }

    #[core::prelude::v1::test]
    fn the_view_moves_no_more_than_needed() {
        let view = 100. ..600.;
        assert_eq!(bring(150. ..300., view.clone()), None);
        assert_eq!(bring(550. ..700., view.clone()), Some(216.));
        assert_eq!(bring(20. ..200., view.clone()), Some(4.));
        // Too long to fit: its start.
        assert_eq!(bring(550. ..5000., view), Some(534.));
    }

    #[core::prelude::v1::test]
    fn reading_starts_at_what_is_visible() {
        let rows = || {
            let row = |id, from, to| (id, Some(from..to));
            [
                row(1, 0., 50.),
                row(2, 60., 150.),
                row(3, 160., 300.),
                row(4, 310., 900.),
                (5, None),
            ]
            .into_iter()
        };
        assert_eq!(on_screen(rows(), None, 100. ..305.), Some(3));
        assert_eq!(on_screen(rows(), Some(2), 100. ..305.), Some(2));
        // Scrolled away from the one in hand.
        assert_eq!(on_screen(rows(), Some(1), 100. ..305.), Some(3));
        // In the middle of a long one.
        assert_eq!(on_screen(rows(), Some(1), 400. ..600.), Some(4));
        assert_eq!(on_screen(std::iter::empty(), Some(1), 0. ..10.), None);
    }

    fn labels(rows: &[Pick]) -> Vec<&str> {
        rows.iter().map(Pick::label).collect()
    }

    #[core::prelude::v1::test]
    fn enter_alone_never_allows_deleting() {
        let offer = |removal| Offer {
            removal,
            always: !removal,
            everything: Some("Allow everything"),
        };
        let rows = approval_picks("rm -r build", "Allow", offer(true), |_, _, _, _| {});
        assert_eq!(labels(&rows), ["No", "Allow: rm -r build"]);
        let rows = approval_picks("", "Allow once", offer(false), |_, _, _, _| {});
        assert_eq!(labels(&rows)[0], "Allow once");
        assert_eq!(labels(&rows).last(), Some(&"No"));
    }

    #[core::prelude::v1::test]
    fn a_reply_offers_its_files_and_code() {
        let reply = "See `src/a.rs:4`.\n\n```sh\nls\n```\n\n```rust\nfn a() {}\n```\n";
        assert_eq!(
            labels(&reply_picks(reply)),
            [
                "Open src/a.rs:4",
                "Run in a terminal: ls",
                "Copy code: ls",
                "Apply to its file: fn a() {}",
                "Insert at the cursor: fn a() {}",
                "Put in a new file: fn a() {}",
                "Copy code: fn a() {}",
            ]
        );
    }
}
