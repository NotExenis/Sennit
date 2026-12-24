//! The assistant that floats on the screen, above every program: you talk to it (or type), it
//! answers in a bubble and works with the mouse and keyboard. This is what it does; how it looks
//! is in `assistant_view.rs`. Its conversation is an ordinary chat, so it is in the chat list too.
//!
//! It may use the computer only after the user agreed in the bubble, until it is closed or the
//! app quits; that is never saved.
//!
//! It normally works through `agents::pilot`, which is much quicker than the full agent and hands
//! over to it when a task needs files, commands or the web.
use super::{Queued, Status, Workbench};
use crate::bridge;
use agents::pilot::Pilot;
use desktop::hotkey::{Hotkey, HotkeyEvent};
use gpui_kit::*;
use std::time::{Duration, Instant};
use store::Provider;

/// Whether it was on screen when the app closed, so it comes back.
const SHOWN: &str = "assistant_shown";

/// Holding the shortcut longer than this is talking while it is held; shorter is a press.
const HELD: Duration = Duration::from_millis(400);

/// Told to the full agent in the assistant's chat, besides the user's own instructions.
pub(crate) const NOTE: &str =
    "The user talks to you through a small assistant that floats on their \
screen, near an edge. They usually speak, so words may be misheard: go by what makes sense. \
They read your answer in a small bubble or hear it: answer in one to three short, plain sentences, \
without headings, tables or lists unless asked. When they ask for something on their computer, do \
it rather than explain how. Your bubble is on your screenshots too: never click or type in it, and \
move or scroll a window when it covers something you need.";

#[derive(Default)]
pub(crate) struct Assistant {
    window: Option<AnyWindowHandle>,
    /// The bubble is unfolded; otherwise only the round button shows.
    pub open: bool,
    pub chat: Option<i64>,
    /// The user let it use the computer.
    pub allowed: bool,
    /// Start listening once the user allowed it.
    then_listen: bool,
    pub said: String,
    pub reply: String,
    pub problem: String,
    /// A spoken conversation is going: with `assistant_listen` on, listen again after each reply.
    talking: bool,
    /// A message was sent and its reply is not there yet.
    waiting: bool,
    hotkey: Option<Hotkey>,
    /// When the shortcut went down, if that started listening.
    pub pressed: Option<Instant>,
    /// What it works with. Kept running between requests, so the next one starts at once.
    pub pilot: Pilot,
    /// The shortcut that works from any program, once there is one.
    pub keys: String,
}

impl Assistant {
    pub fn shown(&self) -> bool {
        self.window.is_some()
    }

    /// A problem in its chat, which is shown in the bubble.
    pub fn failed(&mut self, chat_id: i64, text: &str) {
        if self.chat == Some(chat_id) {
            self.problem = text.to_string();
            self.waiting = false;
            self.talking = false;
        }
    }
}

impl Workbench {
    pub(crate) fn restore_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = self.db.get_setting(SHOWN).ok().flatten();
        // With several windows open only the first one has it.
        if on.as_deref() == Some("on") && crate::launch::is_first() {
            self.show_assistant(false, window, cx);
        }
    }

    pub(crate) fn toggle_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.assistant.shown() {
            self.close_assistant(cx);
        } else {
            self.show_assistant(true, window, cx);
        }
    }

    /// Puts it on screen, as a bubble or as only its button.
    fn show_assistant(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.db.set_setting(SHOWN, "on");
        self.assistant.open = open;
        self.place_assistant(window, cx);
        if self.assistant.hotkey.is_some() {
            return;
        }
        super::pointer::follow(self.assistant.pilot.spots(), cx);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        self.assistant.hotkey = Some(Hotkey::start(move |event| drop(tx.send(event))));
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = rx.recv().await {
                let alive = this.update_in(cx, |this, window, cx| {
                    match event {
                        HotkeyEvent::Ready(keys) => this.assistant.keys = keys,
                        HotkeyEvent::Failed(why) => {
                            eprintln!("no shortcut for the assistant: {why}")
                        }
                        HotkeyEvent::Pressed => {
                            let working = this.assistant_working();
                            this.talk_to_assistant(window, cx);
                            this.assistant.pressed = (!working).then(Instant::now);
                        }
                        HotkeyEvent::Released => {
                            let pressed = this.assistant.pressed.take();
                            if pressed.is_some_and(|p| p.elapsed() >= HELD) {
                                this.done_speaking(window, cx);
                            }
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// (Re)opens its window: the button and the bubble differ in place and size, and not every
    /// system can move a window.
    fn place_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.assistant.window.take();
        let open = self.assistant.open;
        let place = super::assistant_view::Place::named(&self.settings.text("assistant_side"));
        let main = window.window_handle();
        let wb = cx.entity();
        cx.spawn_in(window, async move |this, cx| {
            let new = super::assistant_view::open_window(wb, main, open, place, cx).await;
            this.update(cx, |this, cx| {
                match new {
                    // Closed or folded again while this one was opening.
                    Ok(w) if this.assistant.window.is_some() || this.assistant.open != open => {
                        close(w, cx)
                    }
                    Ok(w) => this.assistant.window = Some(w),
                    Err(e) => {
                        this.notice = format!("The assistant could not be put on screen: {e}");
                    }
                }
                if let Some(old) = old {
                    close(old, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn unfold_assistant(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.assistant.open == open && self.assistant.shown() {
            return;
        }
        if !open {
            self.assistant.talking = false;
            self.assistant_hush(cx);
        }
        self.assistant.open = open;
        self.place_assistant(window, cx);
        cx.notify();
    }

    /// Takes it off the screen, and the computer away from it.
    pub(crate) fn close_assistant(&mut self, cx: &mut Context<Self>) {
        let _ = self.db.set_setting(SHOWN, "off");
        self.stop_assistant(cx);
        if self.computer.allowed(self.assistant.chat) && self.assistant.chat.is_some() {
            self.computer_off(cx);
        }
        let old = std::mem::take(&mut self.assistant);
        old.pilot.rest();
        if let Some(w) = old.window {
            close(w, cx);
        }
        cx.notify();
    }

    /// The button on screen, the shortcut, or `sennit --talk`: stops it when it is busy, else
    /// listens (or ends the sentence it is listening to).
    pub(crate) fn talk_to_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.assistant_working() {
            self.stop_assistant(cx);
            return;
        }
        if !self.assistant.shown() {
            self.show_assistant(true, window, cx);
        } else {
            self.unfold_assistant(true, window, cx);
        }
        self.assistant.problem.clear();
        if !self.assistant.allowed {
            self.assistant.then_listen = true;
            cx.notify();
            return;
        }
        self.assistant.talking = true;
        self.ready_assistant();
        self.microphone(true, window, cx);
    }

    /// The quick way of working is on.
    pub(crate) fn assistant_is_quick(&self) -> bool {
        self.settings.bool("assistant_quick")
    }

    /// The model it works with; `None` is the one the chat has.
    pub(crate) fn assistant_model(&self) -> Option<String> {
        Some(self.settings.text("assistant_model")).filter(|m| m != "chat")
    }

    /// Gets everything going while the user still speaks.
    fn ready_assistant(&self) {
        let account = match self.assistant.chat {
            Some(id) => self.chat_account(id),
            None => self.assistant_account(),
        };
        let row = account.and_then(|id| self.accounts.iter().find(|r| r.account.id == id));
        let Some(row) = row.filter(|r| r.account.provider == Provider::Claude) else {
            return;
        };
        if self.assistant_is_quick() {
            let model = self
                .assistant_model()
                .or_else(|| self.choice_for(self.assistant.chat, Provider::Claude).model);
            let about = self.settings.text("agent_instructions");
            let _guard = bridge::enter();
            let dir = std::path::Path::new(&row.account.dir);
            self.assistant.pilot.prepare(dir, model, &about);
        }
    }

    pub(crate) fn allow_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.assistant.allowed = true;
        if std::mem::take(&mut self.assistant.then_listen) {
            self.talk_to_assistant(window, cx);
        }
        cx.notify();
    }

    /// Its reply is being made (not just background work that still runs).
    pub(crate) fn assistant_working(&self) -> bool {
        let run = self.assistant.chat.and_then(|id| self.runs.get(&id));
        run.is_some_and(|r| !r.waiting)
    }

    pub(crate) fn stop_assistant(&mut self, cx: &mut Context<Self>) {
        self.assistant.talking = false;
        self.assistant.waiting = false;
        self.assistant_hush(cx);
        if let Some(id) = self.assistant.chat {
            if self.runs.contains_key(&id) {
                self.assistant.reply = "Stopped.".into();
                self.stop_chat(id, cx);
            }
        }
        cx.notify();
    }

    /// Stops listening and reading aloud, if that was for the assistant.
    pub(crate) fn assistant_hush(&mut self, cx: &mut Context<Self>) {
        if self.voice.assistant {
            self.cancel_voice(cx);
        }
    }

    /// Starts a new conversation. The old one stays in the chat list.
    pub(crate) fn new_assistant_chat(&mut self, cx: &mut Context<Self>) {
        self.stop_assistant(cx);
        self.assistant.pilot.rest();
        let a = &mut self.assistant;
        a.chat = None;
        for text in [&mut a.said, &mut a.reply, &mut a.problem] {
            text.clear();
        }
        cx.notify();
    }

    /// The account it uses: its chat's, else the one picked in the app, else the first Claude one.
    fn assistant_account(&self) -> Option<i64> {
        let ready = |id: &i64| {
            self.accounts.iter().any(|r| {
                r.account.id == *id
                    && r.account.provider == Provider::Claude
                    && r.status == Status::Ready
            })
        };
        let first = self.accounts.iter().map(|r| r.account.id).find(ready);
        self.selected.filter(ready).or(first)
    }

    /// Sends what was said or typed in the bubble.
    pub(crate) fn ask_assistant(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        self.assistant.problem.clear();
        self.voice.forget_problem();
        let chat = match self.assistant.chat {
            Some(id) => id,
            None => {
                let Some(account) = self.assistant_account() else {
                    self.assistant.problem =
                        "This needs a Claude account that is signed in. Add one in Sennit under \
                         Accounts."
                            .into();
                    cx.notify();
                    return false;
                };
                match self.db.create_chat(&super::chat::title_from(text)) {
                    Ok(chat) => {
                        let _ = self.db.set_chat_account(chat.id, account);
                        self.assistant.chat = Some(chat.id);
                        chat.id
                    }
                    Err(e) => {
                        self.assistant.problem = format!("Could not start a chat: {e}");
                        cx.notify();
                        return false;
                    }
                }
            }
        };
        if self.assistant.allowed && !self.computer.allowed(Some(chat)) {
            self.give_computer(Some(chat), cx);
            // Giving it away takes it from whoever had it, which may have been an older
            // conversation of the assistant.
            self.assistant.allowed = true;
        }
        self.assistant.said = text.to_string();
        self.assistant.reply.clear();
        self.assistant.waiting = true;
        if self.runs.contains_key(&chat) {
            let message = Queued {
                chat_id: chat,
                text: text.to_string(),
                files: Vec::new(),
            };
            self.steer(message, window, cx);
        } else if !self.dispatch(Some(chat), text.to_string(), &[], window, cx) {
            self.assistant.waiting = false;
            if self.assistant.problem.is_empty() {
                self.assistant.problem = if self.notice.is_empty() {
                    "It could not be sent. Try again in a moment.".into()
                } else {
                    self.notice.clone()
                };
            }
        }
        cx.notify();
        true
    }

    /// Its reply is there. Returns whether a spoken conversation goes on after it.
    pub(crate) fn assistant_replied(&mut self, chat_id: i64, text: &str) -> bool {
        if self.assistant.chat != Some(chat_id) {
            return false;
        }
        if !text.trim().is_empty() {
            self.assistant.reply = text.trim().to_string();
        }
        std::mem::take(&mut self.assistant.waiting)
            && self.assistant.talking
            && self.settings.bool("assistant_listen")
    }

    /// Listens for the next thing the user says, unless something else came up.
    pub(crate) fn assistant_listens_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            // The turn is still being wrapped up, and the voice may echo.
            cx.background_executor()
                .timer(Duration::from_millis(350))
                .await;
            this.update_in(cx, |this, window, cx| {
                let id = this.assistant.chat.unwrap_or_default();
                let free = this.assistant.open
                    && this.assistant.talking
                    && this.assistant.allowed
                    && !this.assistant_working()
                    && !this.approvals.contains_key(&id)
                    && this.voice.is_off();
                if free {
                    this.microphone(true, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Nothing was said for a while: the conversation is over.
    pub(crate) fn assistant_heard_nothing(&mut self) {
        self.assistant.talking = false;
    }

    /// Shows its chat in the app.
    pub(crate) fn open_assistant_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.activate_window();
        if let Some(id) = self.assistant.chat {
            self.select_chat(id, window, cx);
        }
        self.show_chat_pane();
        cx.notify();
    }
}

fn close(window: AnyWindowHandle, cx: &mut App) {
    // Not from inside one of its own events.
    cx.defer(move |cx| {
        window.update(cx, |_, w, _| w.remove_window()).ok();
    });
}
