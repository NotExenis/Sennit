//! Chats left idle past the lifetime of Claude's prompt cache: continuing one makes the model
//! read the whole conversation again at full price, so the user can start fresh instead.
use super::chat::continues_on;
use super::{ActiveRun, Workbench};
use crate::usage;
use crate::widgets::banner;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme, Sizable};
use gpui_kit::*;
use store::{Account, Message, SessionUse};

/// How long Claude keeps a conversation cached after its last use.
const CACHE_SECS: i64 = 60 * 60;

/// Smaller chats are cheap to read again: starting fresh would hardly save anything.
const WORTH_ASKING_TOKENS: i64 = 60_000;

/// What to do with an idle chat's next message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Choice {
    Continue,
    StartFresh,
}

/// Whether continuing a session left like this is worth asking about.
fn worth_asking(state: &SessionUse, now: i64) -> bool {
    now - state.used_at >= CACHE_SECS && state.context_tokens >= WORTH_ASKING_TOKENS
}

/// "1 hour", "4 hours", "2 days".
fn idle_time(secs: i64) -> String {
    let (n, unit) = match secs / 3600 {
        h if h >= 48 => (h / 24, "day"),
        h => (h.max(1), "hour"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

impl Workbench {
    /// Remembers when the chat's session was used and how large it was.
    pub(crate) fn record_session_use(&self, chat_id: i64, run: &ActiveRun) {
        if let Some(tokens) = run.context_tokens {
            let state = SessionUse {
                used_at: usage::now(),
                context_tokens: i64::try_from(tokens).unwrap_or(i64::MAX),
                window: run.window.and_then(|w| i64::try_from(w).ok()),
            };
            let _ = self.db.set_session_use(chat_id, run.account.id, state);
        }
    }

    /// Carries out the choice made for this chat, just before its next message is stored.
    pub(crate) fn apply_idle_choice(&mut self, chat_id: i64, prior: &[Message], account: &Account) {
        let choice = self.idle_choices.remove(&chat_id);
        if choice != Some(Choice::StartFresh) || !continues_on(prior, account.id) {
            return;
        }
        if self.db.forget_session(chat_id, account.id).is_err() {
            return;
        }
        let note = "Started a fresh session from a summary of this chat";
        self.add_note(chat_id, note);
    }

    /// The idle session the next message in the chat on screen would continue.
    fn idle_session(&self, now: i64) -> Option<SessionUse> {
        let (chat_id, account_id) = (self.current?, self.selected?);
        if self.run_here().is_some()
            || self.editing.is_some()
            || self.approvals.contains_key(&chat_id)
            || !continues_on(&self.messages, account_id)
        {
            return None;
        }
        let cwd = self.shown_session_dir();
        self.db
            .session_use(chat_id, account_id, &cwd.to_string_lossy())
            .ok()
            .flatten()
            .filter(|s| worth_asking(s, now))
    }

    /// Says what continuing an idle chat costs and offers a fresh start. Sending without
    /// choosing continues.
    pub(crate) fn idle_bar(&self, now: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.idle_session(now)?;
        let chat_id = self.current?;
        let color = cx.theme().info;
        let me = cx.entity().downgrade();
        let choose = move |choice: Option<Choice>| {
            let me = me.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                me.update(cx, |this, cx| {
                    match choice {
                        Some(c) => this.idle_choices.insert(chat_id, c),
                        None => this.idle_choices.remove(&chat_id),
                    };
                    cx.notify();
                })
                .ok();
            }
        };
        let buttons = div().flex().flex_wrap().gap_1p5();
        let (text, buttons) = match self.idle_choices.get(&chat_id) {
            Some(Choice::Continue) => return None,
            Some(Choice::StartFresh) => (
                "Your next message starts a fresh session from a summary of this chat.".to_string(),
                buttons.child(
                    Button::new("idle-undo")
                        .xsmall()
                        .label("Undo")
                        .on_click(choose(None)),
                ),
            ),
            None => (
                format!(
                    "This chat has been idle for {}. Continuing re-reads about {}k tokens at \
                     full price. A fresh start uses far fewer, but the agent only gets a summary.",
                    idle_time(now - state.used_at),
                    (state.context_tokens + 500) / 1000
                ),
                buttons
                    .child(
                        Button::new("idle-continue")
                            .xsmall()
                            .label("Continue")
                            .on_click(choose(Some(Choice::Continue))),
                    )
                    .child(
                        Button::new("idle-fresh")
                            .xsmall()
                            .label("Start fresh from a summary")
                            .on_click(choose(Some(Choice::StartFresh))),
                    ),
            ),
        };
        Some(
            banner(text, color)
                .flex()
                .flex_col()
                .items_start()
                .gap_1p5()
                .child(buttons)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn asks_only_for_large_chats_past_the_cache_lifetime() {
        let state = |context_tokens| SessionUse {
            used_at: 1_000,
            context_tokens,
            window: None,
        };
        assert!(worth_asking(&state(120_000), 1_000 + CACHE_SECS));
        assert!(!worth_asking(&state(120_000), 1_000 + CACHE_SECS - 1));
        assert!(!worth_asking(&state(20_000), 1_000 + 10 * CACHE_SECS));
    }

    #[core::prelude::v1::test]
    fn idle_time_reads_naturally() {
        assert_eq!(idle_time(3_600), "1 hour");
        assert_eq!(idle_time(4 * 3_600 + 1_800), "4 hours");
        assert_eq!(idle_time(47 * 3_600), "47 hours");
        assert_eq!(idle_time(72 * 3_600), "3 days");
    }
}
