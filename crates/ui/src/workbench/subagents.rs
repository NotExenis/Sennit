//! Subagents as chats of their own: each one an agent starts gets a chat inside the chat it
//! belongs to, with its task, steps and answer. They can be read, not written to.
use super::chat::mount_text;
use super::{ToolCard, Workbench};
use crate::widgets::dot;
use agents::AgentEvent;
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use store::{Account, Chat, Role};

/// A subagent at work. What it did is stored as it happens; only running tools live here.
pub struct SubRun {
    pub parent: i64,
    pub account: Account,
    pub tools: Vec<ToolCard>,
    /// The last thing it wrote, to not store its final answer twice.
    said: String,
}

/// The parent of each subagent chat in `chats`.
pub(crate) fn parents(chats: &[Chat]) -> impl Iterator<Item = (i64, i64)> + '_ {
    chats.iter().filter_map(|c| Some((c.id, c.parent?)))
}

/// The chats as the list shows them: each main chat with its subagents, oldest first. The
/// order of the main chats is kept.
pub(crate) fn grouped(chats: &[Chat]) -> Vec<(&Chat, Vec<&Chat>)> {
    let ids: HashSet<i64> = chats.iter().map(|c| c.id).collect();
    let mut subs: HashMap<i64, Vec<&Chat>> = HashMap::new();
    let mut main = Vec::new();
    for c in chats {
        match c.parent.filter(|p| ids.contains(p)) {
            Some(p) => subs.entry(p).or_default().push(c),
            None => main.push(c),
        }
    }
    main.into_iter()
        .map(|c| {
            let mut own = subs.remove(&c.id).unwrap_or_default();
            own.sort_by_key(|s| s.id);
            (c, own)
        })
        .collect()
}

/// The name of a subagent's chat: its task, after its kind when that says something.
pub(crate) fn title(task: &str, kind: &str) -> String {
    let task = task.trim();
    match (task.is_empty(), kind.trim()) {
        (true, "") => "Subagent".into(),
        (true, kind) => kind.into(),
        (false, "" | "general-purpose") => task.into(),
        (false, kind) => format!("{kind}: {task}"),
    }
}

/// What a chat waits for once its reply is over: subagents and background commands.
pub(crate) fn waiting_text(subagents: usize, commands: &[String]) -> String {
    let subs = match subagents {
        1 => "1 subagent".into(),
        n => format!("{n} subagents"),
    };
    let cmds = match commands {
        [one] if !one.is_empty() && subagents == 0 => format!("a background command: {one}"),
        [_] => "1 background command".into(),
        many => format!("{} background commands", many.len()),
    };
    match (subagents, commands.len()) {
        (0, 0) => "Thinking…".into(),
        (_, 0) => format!("Waiting for {subs}…"),
        (0, _) => format!("Waiting for {cmds}…"),
        _ => format!("Waiting for {subs} and {cmds}…"),
    }
}

impl Workbench {
    /// The main chat of the subagent chat on screen, if one is.
    pub(crate) fn shown_parent(&self) -> Option<i64> {
        self.sub_parents.get(&self.current?).copied()
    }

    /// The chat on screen is a working subagent of `chat_id`.
    pub(crate) fn shows_subagent_of(&self, chat_id: i64) -> bool {
        let sub = self.current.and_then(|id| self.subs.get(&id));
        sub.is_some_and(|s| s.parent == chat_id)
    }

    pub(crate) fn working_subagents(&self, chat: Option<i64>) -> usize {
        let of = |s: &&SubRun| Some(s.parent) == chat;
        self.subs.values().filter(of).count()
    }

    pub(super) fn subagent_started(
        &mut self,
        chat_id: i64,
        id: String,
        title: &str,
        prompt: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        let account = run.account.clone();
        // The same subagent given more work goes on in its chat.
        let chat = match run.subagents.get(&id) {
            Some(chat) => *chat,
            None => {
                let chat = match self.db.create_sub_chat(chat_id, title) {
                    Ok(c) => c.id,
                    Err(e) => {
                        self.chat_notice(chat_id, format!("Could not create chat: {e}"));
                        return;
                    }
                };
                run.subagents.insert(id, chat);
                let _ = self.db.set_chat_account(chat, account.id);
                // Unfold for the first one only, so folding it again lasts.
                if run.subagents.len() == 1 {
                    self.open_groups.insert(chat_id);
                }
                chat
            }
        };
        self.subs.entry(chat).or_insert(SubRun {
            parent: chat_id,
            account,
            tools: Vec::new(),
            said: String::new(),
        });
        if !prompt.is_empty() {
            self.add_sub_message(chat, Role::User, prompt, None);
        }
        self.refresh_chats(cx);
    }

    /// The chat of subagent `id` of the run in `chat_id`, while it works.
    fn sub_chat(&self, chat_id: i64, id: &str) -> Option<i64> {
        let chat = *self.runs.get(&chat_id)?.subagents.get(id)?;
        self.subs.contains_key(&chat).then_some(chat)
    }

    pub(super) fn subagent_event(
        &mut self,
        chat_id: i64,
        id: &str,
        ev: AgentEvent,
        mount: &Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.sub_chat(chat_id, id) else {
            return;
        };
        let Some(sub) = self.subs.get_mut(&chat) else {
            return;
        };
        match ev {
            AgentEvent::TextDelta(text) => {
                sub.said = text.clone();
                let account = sub.account.clone();
                self.add_sub_message(chat, Role::Assistant, &text, Some(&account));
            }
            AgentEvent::ToolUse { id, summary, .. } => sub.tools.push(ToolCard {
                id,
                summary: mount_text(mount, &summary),
                ok: None,
                at: 0,
            }),
            AgentEvent::ToolResult {
                id,
                is_error,
                change,
            } => {
                if let Some(i) = sub.tools.iter().position(|t| t.id == id) {
                    let mut tool = sub.tools.remove(i);
                    tool.ok = Some(!is_error);
                    self.save_tools(chat, &[tool], &[]);
                }
                if let Some(change) = change {
                    self.apply_change(chat_id, change, window, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn subagent_done(
        &mut self,
        chat_id: i64,
        id: &str,
        ok: bool,
        report: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.sub_chat(chat_id, id) else {
            return;
        };
        let Some(sub) = self.subs.remove(&chat) else {
            return;
        };
        self.save_tools(chat, &sub.tools, &[]);
        if let Some(r) = report.filter(|r| r.trim() != sub.said.trim()) {
            self.add_sub_message(chat, Role::Assistant, &r, Some(&sub.account));
        }
        if !ok {
            self.add_sub_message(chat, Role::Note, "The subagent did not finish", None);
        }
        cx.notify();
    }

    /// The run of `chat_id` is over, so whatever subagents still worked are gone too.
    pub(super) fn end_subagents(&mut self, chat_id: i64, cx: &mut Context<Self>) {
        let left: Vec<i64> = self
            .subs
            .iter()
            .filter(|(_, s)| s.parent == chat_id)
            .map(|(chat, _)| *chat)
            .collect();
        for chat in left {
            if let Some(sub) = self.subs.remove(&chat) {
                self.save_tools(chat, &sub.tools, &[]);
                self.add_sub_message(chat, Role::Note, "Stopped with its main chat", None);
            }
        }
        cx.notify();
    }

    fn add_sub_message(&mut self, chat: i64, role: Role, text: &str, account: Option<&Account>) {
        match self.db.add_message(chat, role, text, account) {
            Ok(m) => self.show_message(m),
            Err(e) => self.chat_notice(chat, format!("Could not save message: {e}")),
        }
    }

    /// Before chat `id` is deleted: lets go of it as a subagent, and of its own subagents.
    pub(super) fn forget_subagents(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let own: Vec<i64> = self
            .sub_parents
            .iter()
            .filter(|(_, p)| **p == id)
            .map(|(c, _)| *c)
            .collect();
        for chat in own {
            self.subs.remove(&chat);
            self.close_chat_tab(Some(chat), window, cx);
            self.parked.remove(&Some(chat));
            self.sub_parents.remove(&chat);
        }
        self.subs.remove(&id);
        if let Some(run) = self
            .sub_parents
            .remove(&id)
            .and_then(|p| self.runs.get_mut(&p))
        {
            run.subagents.retain(|_, chat| *chat != id);
        }
        self.open_groups.remove(&id);
    }

    /// What a subagent's chat shows in place of the composer.
    pub(super) fn subagent_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let parent = self.shown_parent()?;
        let working = self.current.is_some_and(|id| self.subs.contains_key(&id));
        let theme = cx.theme().clone();
        let (color, state) = if working {
            (theme.primary, "Subagent working for")
        } else {
            (theme.muted_foreground, "Subagent of")
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_4()
                .py_3()
                .border_t_1()
                .border_color(theme.border)
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(dot(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("{state} “{}”", self.chat_title(parent))),
                )
                .child(
                    Button::new("open-main-chat")
                        .small()
                        .label("Open main chat")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_chat(parent, window, cx)
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: i64, parent: Option<i64>) -> Chat {
        Chat {
            id,
            title: format!("c{id}"),
            parent,
            folder: None,
        }
    }

    #[core::prelude::v1::test]
    fn the_chat_says_what_it_waits_for() {
        let cmds = ["Build".to_string(), String::new()];
        assert_eq!(waiting_text(2, &[]), "Waiting for 2 subagents…");
        assert_eq!(
            waiting_text(0, &cmds[..1]),
            "Waiting for a background command: Build…"
        );
        assert_eq!(
            waiting_text(1, &cmds),
            "Waiting for 1 subagent and 2 background commands…"
        );
    }

    #[core::prelude::v1::test]
    fn subagents_are_listed_under_their_chat() {
        // As the database gives them: latest activity first.
        let chats = [
            chat(5, Some(1)),
            chat(3, None),
            chat(4, Some(1)),
            chat(1, None),
            chat(9, Some(7)),
        ];
        let got: Vec<(i64, Vec<i64>)> = grouped(&chats)
            .iter()
            .map(|(c, s)| (c.id, s.iter().map(|c| c.id).collect()))
            .collect();
        // One whose parent is not in the list still shows.
        assert_eq!(got, [(3, vec![]), (1, vec![4, 5]), (9, vec![])]);
    }

    #[core::prelude::v1::test]
    fn names_subagents_by_their_task() {
        assert_eq!(title("Read b.txt", "general-purpose"), "Read b.txt");
        assert_eq!(title("Find uses", "Explore"), "Explore: Find uses");
        assert_eq!(title(" ", ""), "Subagent");
        assert_eq!(title("", "Plan"), "Plan");
    }
}
