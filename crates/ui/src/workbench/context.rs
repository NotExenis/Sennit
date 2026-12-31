//! How full the agent's memory of a chat is, going on from a summary when it gets full, and what
//! each reply took.
use super::chat::continues_on;
use super::{ActiveRun, Workbench};
use crate::tool_calls::seconds;
use agents::Tokens;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::*;
use gpui_kit::*;
use std::time::{Duration, Instant};
use store::{Message, ReplyCost, Role};

actions!(context, [SummarizeChat]);

/// From here on, in percent, the meter stands out: Claude shortens the chat by itself when it is
/// full, and then decides alone what to keep.
const NEARLY_FULL: i64 = 80;

const ASK: &str = "Summarize this chat, to go on in a fresh session.";
/// Goes to the agent with it.
const HOW: &str = "Write the summary for another assistant that knows nothing of this chat and \
    has to go on with the work from your text alone. Cover: what I want and the rules I gave, \
    what was decided and why, what was done and in which files, what is not finished or did not \
    work, and the next step. Stay under 600 words. Write from what you know: use no tools, and \
    do not start on the next step.";
const DONE: &str = "Started a fresh session from the summary above";

/// "950", "1.8k", "45k", "1.2M".
pub(super) fn count(tokens: i64) -> String {
    let short = |n: f64, unit: &str| {
        let text = format!("{n:.1}");
        format!("{}{unit}", text.strip_suffix(".0").unwrap_or(&text))
    };
    match tokens {
        n if n < 1_000 => n.to_string(),
        n if n < 10_000 => short(n as f64 / 1e3, "k"),
        n if n < 999_500 => format!("{}k", (n + 500) / 1_000),
        n => short(n as f64 / 1e6, "M"),
    }
}

/// The part of the window that is used, in percent.
fn percent(used: i64, window: i64) -> i64 {
    (used * 100 / window.max(1)).clamp(0, 100)
}

/// The window of the model a chat runs on, out of those the CLI used in the run: it also does
/// small jobs on other models.
pub(super) fn window_of(model: Option<&str>, windows: &[(String, u64)]) -> Option<u64> {
    let base = |id: &str| id.split('[').next().unwrap_or(id).to_owned();
    let model = model?;
    let exact = windows.iter().find(|(id, _)| id == model);
    let near = || windows.iter().find(|(id, _)| base(id) == base(model));
    exact.or_else(near).map(|(_, n)| *n).filter(|n| *n > 0)
}

/// What a new session has to be told: everything, or what came since the last summary.
pub(super) fn to_carry_over(messages: &[Message]) -> &[Message] {
    let noted = messages
        .iter()
        .rposition(|m| m.role == Role::Note && m.content == DONE);
    let summary = noted.and_then(|at| {
        messages[..at]
            .iter()
            .rposition(|m| m.role == Role::Assistant)
    });
    &messages[summary.unwrap_or(0)..]
}

/// The time and tokens of the reply that is being written.
pub struct Spent {
    since: Instant,
    tokens: Option<Tokens>,
}

impl Spent {
    pub fn new() -> Self {
        Self {
            since: Instant::now(),
            tokens: None,
        }
    }

    pub fn add(&mut self, step: Tokens) {
        let all = self.tokens.get_or_insert_default();
        all.fresh += step.fresh;
        all.cached += step.cached;
        all.written += step.written;
    }

    pub fn cost(&self) -> ReplyCost {
        let int = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        ReplyCost {
            ms: i64::try_from(self.since.elapsed().as_millis()).unwrap_or(i64::MAX),
            tokens: self
                .tokens
                .map(|t| (int(t.fresh), int(t.cached), int(t.written))),
        }
    }
}

/// "42s · 1.8k tokens".
pub(super) fn cost_label(cost: &ReplyCost) -> String {
    let time = seconds(Duration::from_millis(cost.ms.max(0) as u64));
    match cost.tokens {
        Some((.., written)) => format!("{time} · {} tokens", count(written)),
        None => time,
    }
}

pub(super) fn cost_details(cost: &ReplyCost) -> String {
    let time = seconds(Duration::from_millis(cost.ms.max(0) as u64));
    let mut text = format!("Took {time}, with the time it waited for you");
    if let Some((fresh, cached, written)) = cost.tokens {
        text.push_str(&format!(
            "\nWrote {} tokens\nRead {} new tokens, and {} again from the cache (much cheaper)\n\
             Subagents are not counted",
            count(written),
            count(fresh),
            count(cached)
        ));
    }
    text
}

impl Workbench {
    /// Tokens in the session the next message goes to, and its window if that is known.
    fn context_use(&self) -> Option<(i64, Option<i64>)> {
        let int = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        let (chat, account) = (self.current?, self.selected?);
        let running = self.run_here();
        let cwd = running.map_or_else(|| self.shown_session_dir(), |r| r.cwd.clone());
        let account = running.map_or(account, |r| r.account.id);
        if running.is_none() && !continues_on(&self.messages, account) {
            return None;
        }
        let stored = self.db.session_use(chat, account, &cwd.to_string_lossy());
        let stored = stored.ok().flatten();
        let now = running.and_then(|r| r.context_tokens).map(int);
        let window = running.and_then(|r| r.window).map(int);
        Some((
            now.or(stored.map(|s| s.context_tokens))?,
            window.or(stored.and_then(|s| s.window)),
        ))
    }

    /// Shows how full the session is, next to the usage of the account.
    pub(super) fn context_meter(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (used, window) = self.context_use()?;
        let full = window.map(|w| percent(used, w));
        let nearly = full.is_some_and(|p| p >= NEARLY_FULL);
        let theme = cx.theme();
        let color = if nearly {
            theme.warning
        } else {
            theme.muted_foreground
        };
        let label = full.map_or_else(|| count(used), |p| format!("{p}%"));
        let size = match window {
            Some(w) => format!("{} of {} tokens", count(used), count(w)),
            None => format!("{} tokens", count(used)),
        };
        let me = cx.entity().downgrade();
        Some(
            Button::new("context-meter")
                .xsmall()
                .ghost()
                .child(
                    div()
                        .text_xs()
                        .text_color(color)
                        .child(format!("Context {label}")),
                )
                .tooltip(format!(
                    "The agent has {size} of this chat in mind. Every message makes it read them again."
                ))
                .dropdown_menu(move |menu, _, _| {
                    let me = me.clone();
                    menu.label(format!("In the agent's mind: {size}")).item(
                        PopupMenuItem::new("Summarize and continue in a fresh session").on_click(
                            move |_, window, cx| {
                                me.update(cx, |this, cx| this.summarize_chat(window, cx))
                                    .ok();
                            },
                        ),
                    )
                }),
        )
    }

    /// Has the agent summarize the chat. After that reply its session is dropped, so the next
    /// message starts one that only knows the summary. The chat itself stays whole.
    fn summarize_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let said = |m: &Message| m.role == Role::Assistant;
        let problem = if self.run_here().is_some() {
            Some("Wait until this reply is done.")
        } else if self.shown_parent().is_some() || !self.messages.iter().any(said) {
            Some("There is nothing to summarize yet.")
        } else if self.editing.is_some() || self.planning {
            Some("Send or cancel what you are editing first.")
        } else {
            None
        };
        if let Some(problem) = problem {
            self.info_notice = problem.into();
            cx.notify();
            return;
        }
        let Some(chat) = self.current else {
            return;
        };
        self.summarizing.insert(chat);
        if !self.dispatch(Some(chat), ASK.into(), &[], window, cx) {
            self.summarizing.remove(&chat);
        }
        // The menu or palette this came from had the keyboard.
        self.chat_input.update(cx, |s, cx| s.focus(window, cx));
    }

    /// The prompt for a turn: with how to do it, if it is to write a summary.
    pub(super) fn how_to_summarize(&self, chat: i64, text: String) -> String {
        if self.summarizing.contains(&chat) {
            format!("{text}\n\n{HOW}")
        } else {
            text
        }
    }

    /// A reply ended well. If it was the summary, the chat goes on from it.
    pub(super) fn summary_written(&mut self, chat: i64, run: &ActiveRun) {
        if self.summarizing.remove(&chat) && self.db.forget_session(chat, run.account.id).is_ok() {
            self.add_note(chat, DONE);
        }
    }
}

pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &SummarizeChat, w, cx| this.summarize_chat(w, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn token_counts_are_short() {
        let all = [
            0, 950, 1_000, 1_840, 9_960, 45_499, 999_400, 999_600, 1_250_000,
        ];
        assert_eq!(
            all.map(count),
            ["0", "950", "1k", "1.8k", "10k", "45k", "999k", "1M", "1.2M"]
        );
        assert_eq!(percent(45_000, 200_000), 22);
        assert_eq!(percent(300_000, 200_000), 100);
        assert_eq!(percent(5, 0), 100);
    }

    #[core::prelude::v1::test]
    fn the_window_is_that_of_the_chats_own_model() {
        let used = [
            ("small".to_string(), 200_000),
            ("big[1m]".into(), 1_000_000),
        ];
        assert_eq!(window_of(Some("big[1m]"), &used), Some(1_000_000));
        assert_eq!(window_of(Some("big"), &used), Some(1_000_000));
        assert_eq!(window_of(Some("other"), &used), None);
        assert_eq!(window_of(None, &used), None);
    }

    #[core::prelude::v1::test]
    fn adds_up_the_steps_of_a_reply() {
        let mut spent = Spent::new();
        assert_eq!(spent.cost().tokens, None);
        for written in [100, 1_700] {
            spent.add(Tokens {
                fresh: 10,
                cached: 5_000,
                written,
            });
        }
        assert_eq!(spent.cost().tokens, Some((20, 10_000, 1_800)));
        let cost = ReplyCost {
            ms: 72_400,
            ..spent.cost()
        };
        assert_eq!(cost_label(&cost), "1m 12s · 1.8k tokens");
        let timed = ReplyCost {
            tokens: None,
            ..cost
        };
        assert_eq!(cost_label(&timed), "1m 12s");
    }

    #[core::prelude::v1::test]
    fn a_fresh_session_starts_at_the_last_summary() {
        let of = |list: &[(Role, &str)]| {
            let made = list.iter().enumerate().map(|(i, (role, content))| Message {
                id: i as i64 + 1,
                chat_id: 1,
                role: *role,
                content: content.to_string(),
                account_id: None,
                account_name: None,
                detail: false,
                answer_at: 0,
                created_at: 0,
                bookmarked: false,
                cost: None,
            });
            made.collect::<Vec<_>>()
        };
        let first = |m: &[Message]| to_carry_over(m).first().map(|m| m.id);
        let mut all = vec![
            (Role::User, "a"),
            (Role::Assistant, "b"),
            (Role::User, ASK),
            (Role::Assistant, "the summary"),
        ];
        assert_eq!(first(&of(&all)), Some(1));
        all.extend([(Role::Note, DONE), (Role::User, "go on")]);
        assert_eq!(first(&of(&all)), Some(4));
        assert_eq!(first(&[]), None);
    }
}
