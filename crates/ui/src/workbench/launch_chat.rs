//! The chat `sennit` was started with in a terminal: which one to open, the options it runs with
//! (kept per chat, see `agents::options`) and the first message.
use super::{SidebarMode, Status, Workbench};
use crate::launch::ChatStart;
use crate::workbench::models::Choice;
use agents::options::{ChatOptions, Resume};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme, Sizable};
use gpui_kit::*;
use std::collections::HashMap;
use std::time::Duration;
use store::{Db, Provider};

/// How long the first message waits for the accounts to be checked.
const ACCOUNT_WAIT_STEPS: usize = 150;
const ACCOUNT_WAIT_STEP: Duration = Duration::from_millis(200);

/// Options per chat; `None` is the new chat nothing was sent in yet.
pub(crate) type PerChat = HashMap<Option<i64>, ChatOptions>;

pub(crate) fn load(db: &Db) -> PerChat {
    db.chat_options()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(id, text)| Some((Some(id), ChatOptions::from_json(&text)?)))
        .collect()
}

impl Workbench {
    /// Opens the chat the command line asked for and sends its first message.
    pub(crate) fn start_launch_chat(
        &mut self,
        start: ChatStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = self.agent_cwd();
        let found = match &start.resume {
            Some(Resume::Latest) => self.db.latest_chat_in(&cwd.to_string_lossy()),
            Some(Resume::Find(what)) => self.db.find_chat(what),
            _ => Ok(None),
        }
        .ok()
        .flatten();
        match found {
            Some(id) => self.select_chat(id, window, cx),
            None => self.new_chat(window, cx),
        }
        let mut problem = match (&start.resume, found) {
            (Some(Resume::Latest), None) => {
                Some("There is no earlier chat in this folder, so this is a new one.".to_string())
            }
            (Some(Resume::Find(what)), None) => Some(format!(
                "There is no chat “{what}” here. Sessions of `claude` itself are not listed in Sennit."
            )),
            _ => None,
        };
        // A prompt meant for another chat or account is not sent, only filled in.
        let mut send = !matches!((&start.resume, found), (Some(Resume::Find(_)), None));
        if start.resume == Some(Resume::Pick) {
            self.agent_view.list = true;
            self.sidebar = SidebarMode::Chats;
            self.sidebar_wanted = true;
            self.sidebar_closed = false;
            send = false;
        }

        match &start.account {
            Some(name) => {
                let wanted = name.to_lowercase();
                let row = self
                    .accounts
                    .iter()
                    .find(|r| r.account.name.to_lowercase() == wanted);
                match row.map(|r| r.account.id) {
                    Some(id) => self.pick_account(id, cx),
                    None => {
                        problem = Some(format!("There is no account called “{name}”."));
                        send = false;
                    }
                }
            }
            // The options are Claude's: use a Claude account unless told otherwise.
            None if !start.options.is_empty() => {
                if self.provider_of(self.selected) != Some(Provider::Claude) {
                    let claude = self
                        .accounts
                        .iter()
                        .find(|r| r.account.provider == Provider::Claude);
                    if let Some(id) = claude.map(|r| r.account.id) {
                        self.pick_account(id, cx);
                    }
                }
            }
            None => {}
        }
        if !start.options.is_empty() {
            let provider = self.provider_of(self.selected).unwrap_or(Provider::Claude);
            let options = ChatOptions {
                provider: provider.label().into(),
                ..start.options
            };
            self.set_chat_options(self.current, options);
        }
        if self.current.is_none() {
            self.new_chat_name = start.name;
        }
        if let Some(p) = problem {
            self.notice = p;
        }
        if let Some(prompt) = start.prompt {
            self.chat_input
                .update(cx, |s, cx| s.set_value(prompt.clone(), window, cx));
            if send {
                self.send_when_ready(prompt, window, cx);
            }
        }
        cx.notify();
    }

    /// Sends the first message once its account is known to be signed in. It stays in the
    /// composer until then, and is left alone if the user changed it or went to another chat.
    fn send_when_ready(&self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        let chat = self.current;
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..ACCOUNT_WAIT_STEPS {
                let done = this.update_in(cx, |this, window, cx| {
                    if this.current != chat
                        || this.chat_input.read(cx).value().as_ref() != prompt.as_str()
                    {
                        return true;
                    }
                    let row = this
                        .accounts
                        .iter()
                        .find(|r| Some(r.account.id) == this.selected);
                    if row.is_some_and(|r| r.status == Status::Checking) {
                        return false;
                    }
                    // Says what is wrong if it cannot be sent, and keeps the text.
                    this.send(window, cx);
                    true
                });
                if done.unwrap_or(true) {
                    return;
                }
                cx.background_executor().timer(ACCOUNT_WAIT_STEP).await;
            }
        })
        .detach();
    }

    pub(crate) fn provider_of(&self, account_id: Option<i64>) -> Option<Provider> {
        let id = account_id?;
        let row = self.accounts.iter().find(|r| r.account.id == id)?;
        Some(row.account.provider)
    }

    /// Changes a chat's options; empty ones are forgotten.
    fn set_chat_options(&mut self, chat: Option<i64>, options: ChatOptions) {
        if let Some(id) = chat {
            let text = (!options.is_empty()).then(|| options.to_json());
            let _ = self.db.set_chat_options(id, text.as_deref());
        }
        if options.is_empty() {
            self.chat_options.remove(&chat);
        } else {
            self.chat_options.insert(chat, options);
        }
    }

    /// The new chat got its first message: its options are kept with it from now on.
    pub(crate) fn keep_new_chat_options(&mut self, chat_id: i64) {
        if let Some(options) = self.chat_options.remove(&None) {
            self.set_chat_options(Some(chat_id), options);
        }
    }

    /// The model and effort a chat runs with: its own, else the ones picked for the provider.
    pub(crate) fn choice_for(&self, chat: Option<i64>, p: Provider) -> Choice {
        let general = self.model_prefs.get(p);
        let own = self
            .chat_options
            .get(&chat)
            .filter(|o| o.provider == p.label());
        Choice {
            model: own
                .and_then(|o| o.model.clone())
                .or_else(|| general.model.clone()),
            effort: own
                .and_then(|o| o.effort.clone())
                .or_else(|| general.effort.clone()),
        }
    }

    /// The user picked a model or effort by hand: the chat's own one no longer counts.
    pub(crate) fn drop_own_choice(&mut self, change: impl FnOnce(&mut ChatOptions)) {
        if let Some(mut options) = self.chat_options.get(&self.current).cloned() {
            change(&mut options);
            self.set_chat_options(self.current, options);
        }
    }

    /// The Claude options a chat's turns run with.
    pub(crate) fn chat_args(&self, chat_id: i64, p: Provider) -> Vec<String> {
        self.chat_options
            .get(&Some(chat_id))
            .filter(|_| p == Provider::Claude)
            .map(|o| o.args.clone())
            .unwrap_or_default()
    }

    /// Shows the options the chat on screen was started with.
    pub(crate) fn options_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let options = self.chat_options.get(&self.current)?;
        if options.args.is_empty() {
            return None;
        }
        let unused = self
            .provider_of(self.selected)
            .is_some_and(|p| p != Provider::Claude);
        let text = if unused {
            format!("Only used with a Claude account: {}", options.summary())
        } else {
            options.summary()
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(
                    Button::new("chat-options-clear")
                        .xsmall()
                        .ghost()
                        .label("Remove")
                        .tooltip("Go on without these options")
                        .on_click(cx.listener(|this, _, _w, cx| {
                            this.drop_own_choice(|o| o.args.clear());
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}
