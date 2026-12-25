//! Several chats at once: the open chats shown as tabs, each with its own draft, attachments
//! and account. Replies run per chat (`Workbench::runs`), so switching never stops one.
use super::{ActiveRun, ChangeRow, Screen, Status, Workbench};
use crate::widgets::{dot, icon_button};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Size, *};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use store::Role;

/// An open chat. `id` is `None` for the new chat nothing was sent in yet (at most one).
#[derive(Clone, Debug, PartialEq)]
pub struct ChatTab {
    pub id: Option<i64>,
    pub title: String,
}

/// The composer of a chat that is not shown, put back when it is.
#[derive(Default)]
pub struct ParkedChat {
    pub text: String,
    pub files: Vec<String>,
    pub editing: Option<i64>,
    pub account: Option<i64>,
}

/// What a chat is doing, for its mark in the tabs and the chat list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ChatState {
    Idle,
    Working,
    /// A refused command waits for the user's answer.
    Asking,
    /// A reply ended while another chat was shown.
    Unread,
}

pub(crate) const NEW_CHAT: &str = "New chat";

/// Makes sure `id` has a tab. An untouched new chat gives its place to an opened one.
fn open_tab(tabs: &mut Vec<ChatTab>, id: Option<i64>, title: &str, from: Option<i64>, blank: bool) {
    if tabs.iter().any(|t| t.id == id) {
        return;
    }
    let tab = ChatTab {
        id,
        title: title.to_string(),
    };
    match tabs.iter().position(|t| t.id.is_none()) {
        Some(i) if blank && from.is_none() => tabs[i] = tab,
        _ => tabs.push(tab),
    }
}

/// The chat to show after the tab at `i` closes: its right neighbour, else the left one.
fn after_close(tabs: &[ChatTab], i: usize) -> Option<&ChatTab> {
    tabs.get(i + 1)
        .or_else(|| i.checked_sub(1).and_then(|p| tabs.get(p)))
}

/// The tab `step` places from `at`, wrapping around.
fn cycle(len: usize, at: usize, step: isize) -> usize {
    (at as isize + step).rem_euclid(len.max(1) as isize) as usize
}

impl Workbench {
    /// The reply running in the chat on screen.
    pub(crate) fn run_here(&self) -> Option<&ActiveRun> {
        self.current.and_then(|id| self.runs.get(&id))
    }

    /// Files the agent changed in the latest turn of the chat on screen.
    pub(crate) fn shown_changes(&self) -> &[ChangeRow] {
        self.current
            .and_then(|id| self.changes.get(&id))
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn chat_state(&self, id: i64) -> ChatState {
        let run = self.runs.get(&id);
        if run.is_some_and(|r| !r.questions.is_empty()) {
            return ChatState::Asking;
        }
        // One that only waits for background work can have something for the user meanwhile.
        if run.is_some_and(|r| !r.waiting) || self.subs.contains_key(&id) {
            ChatState::Working
        } else if self.approvals.contains_key(&id) {
            ChatState::Asking
        } else if self.unread.contains(&id) {
            ChatState::Unread
        } else if run.is_some() {
            ChatState::Working
        } else {
            ChatState::Idle
        }
    }

    /// Shows a chat message as a pop-up, naming the chat when it is not the one on screen.
    pub(crate) fn chat_notice(&mut self, chat_id: i64, text: String) {
        self.assistant.failed(chat_id, &text);
        self.notice = if self.current == Some(chat_id) {
            text
        } else {
            format!("“{}”: {text}", self.chat_title(chat_id))
        };
    }

    pub(crate) fn chat_title(&self, id: i64) -> String {
        let open = self.open_chats.iter().find(|t| t.id == Some(id));
        open.map(|t| t.title.clone())
            .or_else(|| {
                let c = self.chats.iter().find(|c| c.id == id)?;
                Some(c.title.clone())
            })
            .unwrap_or_else(|| "Chat".into())
    }

    /// The account a chat uses: the one picked for it, else the one that answered last.
    pub(crate) fn chat_account(&self, chat_id: i64) -> Option<i64> {
        if self.current == Some(chat_id) {
            return self.selected;
        }
        let usable = |id: &i64| {
            self.accounts
                .iter()
                .any(|r| r.account.id == *id && r.status != Status::SignedOut)
        };
        self.parked
            .get(&Some(chat_id))
            .and_then(|p| p.account)
            .or_else(|| self.db.chat_account(chat_id).ok().flatten())
            .filter(usable)
            .or_else(|| {
                let msgs = self.db.messages(chat_id).unwrap_or_default();
                msgs.iter()
                    .rev()
                    .find(|m| m.role == Role::Assistant)
                    .and_then(|m| m.account_id)
                    .filter(usable)
            })
    }

    /// Picks the account for the chat on screen; other chats keep theirs.
    pub(crate) fn pick_account(&mut self, id: i64, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.remember_account();
        cx.notify();
    }

    pub(crate) fn remember_account(&mut self) {
        if let (Some(chat), Some(account)) = (self.current, self.selected) {
            let _ = self.db.set_chat_account(chat, account);
        }
    }

    /// Puts chat `to` on screen, keeping the draft of the one that was.
    pub(crate) fn show_chat_tab(
        &mut self,
        to: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.screen = Screen::Workbench;
        self.show_chat_pane();
        if let Some(id) = to {
            self.unread.remove(&id);
        }
        if to != self.current {
            let title = to.map_or_else(|| NEW_CHAT.to_string(), |id| self.chat_title(id));
            // Found while the old chat is still current: the account of `to` is its own.
            let account = to.and_then(|id| self.chat_account(id));
            let draft = ParkedChat {
                text: self.chat_input.read(cx).value().to_string(),
                files: std::mem::take(&mut self.attachments),
                editing: self.editing.take(),
                account: self.selected,
            };
            let blank = draft.text.trim().is_empty() && draft.files.is_empty();
            open_tab(&mut self.open_chats, to, &title, self.current, blank);
            self.parked.insert(self.current, draft);
            self.load_chat(to, account, window, cx);
        }
        self.notice.clear();
        cx.notify();
    }

    /// Fills the chat panel with chat `to` and its parked composer.
    fn load_chat(
        &mut self,
        to: Option<i64>,
        account: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.parked.remove(&to).unwrap_or_default();
        self.current = to;
        self.update_chat_home();
        // A new chat starts on the account in use, unless one was picked for it before.
        if let Some(a) = account.or(draft.account) {
            if self.accounts.iter().any(|r| r.account.id == a) {
                self.selected = Some(a);
            }
        }
        self.attachments = draft.files;
        self.editing = draft.editing;
        self.chat_visible = super::chat::CHAT_WINDOW;
        self.chat_input
            .update(cx, |s, cx| s.set_value(draft.text, window, cx));
        self.reload_messages();
        self.scroll_chat_to_end(window);
    }

    pub(crate) fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_chat_tab(None, window, cx);
        self.chat_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub(crate) fn select_chat(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.show_chat_tab(Some(id), window, cx);
    }

    /// Shows the next (`1`) or previous (`-1`) open chat.
    pub(crate) fn cycle_chat(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.open_chats.iter().position(|t| t.id == self.current);
        let next = cycle(self.open_chats.len(), at.unwrap_or(0), step);
        if let Some(id) = self.open_chats.get(next).map(|t| t.id) {
            self.show_chat_tab(id, window, cx);
            self.chat_input.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    /// Closes a chat's tab. The chat stays in the Chats list with its draft, and a reply it
    /// is working on keeps running.
    pub(crate) fn close_chat_tab(
        &mut self,
        id: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.open_chats.iter().position(|t| t.id == id) else {
            return;
        };
        if self.current == id {
            let next = after_close(&self.open_chats, i).and_then(|t| t.id);
            if next.is_none() && id.is_none() {
                return; // the only tab, already a new chat
            }
            self.show_chat_tab(next, window, cx);
        }
        // Showing the next chat may already have taken an untouched new chat's place.
        self.open_chats.retain(|t| t.id != id);
        if id.is_none() {
            self.parked.remove(&None);
        }
        cx.notify();
    }

    /// The mark for what a chat is doing; nothing when idle.
    pub(crate) fn chat_mark(&self, id: Option<i64>, theme: &Theme) -> Option<AnyElement> {
        match self.chat_state(id?) {
            ChatState::Idle => None,
            ChatState::Working => Some(
                Icon::new(IconName::LoaderCircle)
                    .with_size(Size::XSmall)
                    .text_color(theme.primary)
                    .into_any_element(),
            ),
            ChatState::Asking => Some(dot(theme.warning).into_any_element()),
            ChatState::Unread => Some(dot(theme.success).into_any_element()),
        }
    }

    /// The open chats as a row of tabs.
    pub(crate) fn chat_tab_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut row = div()
            .id("chat-tabs")
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scroll();
        for (i, t) in self.open_chats.iter().enumerate() {
            let id = t.id;
            let active = id == self.current;
            let account = match id {
                _ if active => self.selected,
                Some(id) => self.runs.get(&id).map(|r| r.account.id).or_else(|| {
                    // Read from memory only: this runs on every render.
                    self.parked.get(&Some(id)).and_then(|p| p.account)
                }),
                None => self.parked.get(&None).and_then(|p| p.account),
            };
            let mut tip = t.title.clone();
            if let Some(r) = self.accounts.iter().find(|r| Some(r.account.id) == account) {
                tip.push_str(&format!("\nAccount: {}", r.account.name));
            }
            tip.push_str(match id.map(|id| self.chat_state(id)) {
                Some(ChatState::Working) => "\nWorking on a reply",
                Some(ChatState::Asking) => "\nNeeds your OK",
                Some(ChatState::Unread) => "\nNew reply",
                _ => "",
            });
            let tip = SharedString::from(tip);
            let closable = self.open_chats.len() > 1 || id.is_some();
            row = row.child(
                div()
                    .id(("chat-tab", i))
                    .group("chat-tab")
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .h_full()
                    .pl_3()
                    .pr_1()
                    .border_r_1()
                    .border_color(theme.border)
                    .text_sm()
                    .cursor_pointer()
                    .when(active, |d| {
                        // A hover style here too: without one gpui stops tracking the hover and
                        // the tab would still look hovered after another one is shown.
                        let d = d.hover(|d| d.text_color(theme.foreground));
                        d.text_color(theme.foreground).child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .h(px(2.))
                                .bg(theme.primary),
                        )
                    })
                    .when(!active, |d| {
                        d.text_color(theme.muted_foreground)
                            .hover(|d| d.bg(theme.list_hover).text_color(theme.foreground))
                    })
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_chat_tab(id, window, cx);
                        this.chat_input.update(cx, |s, cx| s.focus(window, cx));
                    }))
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_chat_tab(id, window, cx)
                        }),
                    )
                    .children(self.chat_mark(id, &theme))
                    .child(div().max_w(px(150.)).truncate().child(t.title.clone()))
                    .child(
                        div()
                            .size(px(20.))
                            .invisible()
                            .when(closable, |d| {
                                d.when(active, |d| d.visible())
                                    .group_hover("chat-tab", |s| s.visible())
                            })
                            .child(
                                icon_button(("chat-tab-x", i), IconName::X, "Close tab")
                                    .xsmall()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_chat_tab(id, window, cx)
                                    })),
                            ),
                    ),
            );
        }
        row.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: Option<i64>) -> ChatTab {
        ChatTab {
            id,
            title: "t".into(),
        }
    }

    fn ids(tabs: &[ChatTab]) -> Vec<Option<i64>> {
        tabs.iter().map(|t| t.id).collect()
    }

    #[core::prelude::v1::test]
    fn an_untouched_new_chat_gives_its_place_to_an_opened_one() {
        let mut tabs = vec![tab(Some(1)), tab(None)];
        open_tab(&mut tabs, Some(2), "t", None, true);
        assert_eq!(ids(&tabs), [Some(1), Some(2)]);
        // With something typed in it, it stays.
        let mut tabs = vec![tab(None)];
        open_tab(&mut tabs, Some(2), "t", None, false);
        assert_eq!(ids(&tabs), [None, Some(2)]);
        // Coming from another chat, the new chat may hold a draft: leave it.
        open_tab(&mut tabs, Some(3), "t", Some(2), true);
        assert_eq!(ids(&tabs), [None, Some(2), Some(3)]);
        // Already open: nothing changes.
        open_tab(&mut tabs, Some(2), "t", None, true);
        assert_eq!(ids(&tabs), [None, Some(2), Some(3)]);
    }

    #[core::prelude::v1::test]
    fn closing_shows_a_neighbour() {
        let tabs = [tab(Some(1)), tab(Some(2)), tab(Some(3))];
        assert_eq!(after_close(&tabs, 0).unwrap().id, Some(2));
        assert_eq!(after_close(&tabs, 2).unwrap().id, Some(2));
        assert!(after_close(&tabs[..1], 0).is_none());
    }

    #[core::prelude::v1::test]
    fn cycling_wraps_around() {
        assert_eq!(cycle(3, 2, 1), 0);
        assert_eq!(cycle(3, 0, -1), 2);
        assert_eq!(cycle(1, 0, 1), 0);
        assert_eq!(cycle(0, 0, 1), 0);
    }
}
