//! Speaking instead of typing: the microphone button in the composer, the question before the speech
//! model is downloaded, and reading replies aloud (the `voice` crate does the work).
use super::Workbench;
use crate::widgets::icon_button;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::{Size, *};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use voice::model::{self, Model};
use voice::{Recorder, Speech};

/// The assistant takes this much quiet as the end of what was said.
const PAUSE: Duration = Duration::from_millis(900);
/// While the shortcut is held letting go is the end, unless that is never told.
const PAUSE_HELD: Duration = Duration::from_secs(5);
/// It stops listening when nobody says anything for this long.
const NOBODY: Duration = Duration::from_secs(12);

#[derive(Default)]
enum Mic {
    #[default]
    Off,
    /// Asking whether the speech model may be downloaded.
    Asking,
    Downloading {
        done: Arc<AtomicU64>,
        cancel: Arc<AtomicBool>,
    },
    /// Opening the microphone; the system may be asking the user.
    Opening,
    Listening(Recorder),
    Understanding,
}

#[derive(Default)]
pub(crate) struct Voice {
    mic: Mic,
    /// What understands the language of the settings, as of the last press.
    model: Model,
    /// What is heard goes to the floating assistant, not into the composer.
    pub assistant: bool,
    /// Goes up with each start and cancel, so late results of an earlier one are ignored.
    turn: u64,
    problem: String,
    /// The chat whose next reply is read aloud: its last message was spoken.
    answer_in: Option<i64>,
    speaking: Option<Speech>,
}

impl Voice {
    /// Stops reading aloud.
    pub fn quiet(&mut self) {
        self.speaking = None;
        self.answer_in = None;
    }

    pub fn forget_problem(&mut self) {
        self.problem.clear();
    }

    pub fn is_off(&self) -> bool {
        matches!(self.mic, Mic::Off) && self.speaking.is_none()
    }

    /// How loud it is, while listening.
    pub fn level(&self) -> Option<f32> {
        match &self.mic {
            Mic::Listening(recorder) => Some(recorder.hearing().level),
            _ => None,
        }
    }

    /// What there is to say about the microphone and the voice.
    pub fn shows(&self) -> Option<Shows> {
        let (text, offer, busy) = match &self.mic {
            Mic::Asking => (ask_for_model(self.model), Some("Download"), false),
            Mic::Downloading { done, .. } => {
                let done = done.load(Ordering::Relaxed);
                let (done, all) = (mb(done), mb(self.model.size()));
                let text = format!("Downloading the speech model: {done} of {all} MB");
                (text, None, true)
            }
            Mic::Opening => ("Opening the microphone…".into(), None, true),
            Mic::Listening(_) => ("Listening…".into(), None, false),
            Mic::Understanding => ("Working out what you said…".into(), None, true),
            Mic::Off if self.speaking.is_some() => ("Speaking…".into(), None, false),
            Mic::Off if !self.problem.is_empty() => (self.problem.clone(), None, false),
            Mic::Off => return None,
        };
        Some(Shows { text, offer, busy })
    }
}

fn ask_for_model(model: Model) -> String {
    format!(
        "To understand speech on this computer, Sennit needs a speech model: one download of {} MB \
         from {}. What you say is never sent anywhere; only the text of it goes to the assistant. \
         Download it?",
        mb(model.size()),
        model::HOST
    )
}

/// See `Voice::shows`.
pub(crate) struct Shows {
    pub text: String,
    /// Asks whether the speech model may be downloaded: the label of the yes button.
    pub offer: Option<&'static str>,
    pub busy: bool,
}

fn model_dir() -> PathBuf {
    super::data_root().join("voice")
}

const fn mb(bytes: u64) -> u64 {
    bytes / 1_000_000
}

impl Workbench {
    pub(crate) fn microphone_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let listening = matches!(self.voice.mic, Mic::Listening(_));
        let (icon, tip) = if listening {
            (IconName::Square, "Done speaking")
        } else {
            (
                IconName::Mic,
                "Speak a message (understood on this computer)",
            )
        };
        let button = icon_button("microphone", icon, tip)
            .flex_none()
            .selected(listening)
            .disabled(matches!(self.voice.mic, Mic::Opening | Mic::Understanding))
            .on_click(cx.listener(|this, _, window, cx| this.microphone_clicked(window, cx)));
        button.into_any_element()
    }

    pub(crate) fn microphone_clicked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.microphone(false, window, cx);
    }

    /// Starts or ends listening, for the composer or for the floating assistant.
    pub(crate) fn microphone(
        &mut self,
        assistant: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.voice.problem.clear();
        if matches!(self.voice.mic, Mic::Off | Mic::Asking) {
            self.voice.assistant = assistant;
            self.voice.model = Model::for_language(&self.settings.text("voice_language"));
        }
        match &self.voice.mic {
            Mic::Off if !voice::supported() => {
                self.voice.problem =
                    "This processor is too old for speech recognition (it needs AVX2).".into();
            }
            Mic::Off if !self.voice.model.installed(&model_dir()) => self.voice.mic = Mic::Asking,
            Mic::Off => self.start_listening(window, cx),
            Mic::Listening(_) => self.stop_listening(window, cx),
            // The assistant keeps asking: its button is what brought the question up.
            Mic::Asking if assistant => {}
            Mic::Asking => self.voice.mic = Mic::Off,
            Mic::Downloading { .. } | Mic::Opening | Mic::Understanding => {}
        }
        cx.notify();
    }

    fn start_listening(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // It would hear itself.
        self.voice.quiet();
        self.voice.mic = Mic::Opening;
        self.voice.turn += 1;
        let turn = self.voice.turn;
        let opening = cx.background_spawn(async { Recorder::start() });
        // Loading the model takes a moment that would otherwise come after the sentence.
        let model = self.voice.model;
        cx.background_spawn(async move { voice::get_ready(model, &model_dir()) })
            .detach();
        cx.spawn_in(window, async move |this, cx| {
            let opened = opening.await;
            this.update_in(cx, |this, window, cx| {
                // Cancelled meanwhile: dropping the recorder closes the microphone.
                if this.voice.turn != turn {
                    return;
                }
                this.voice.mic = match opened {
                    Ok(recorder) => {
                        if this.voice.assistant {
                            this.notice_the_end(window, cx);
                        }
                        Mic::Listening(recorder)
                    }
                    Err(e) => {
                        this.voice.problem = format!("Could not listen: {e}.");
                        Mic::Off
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Closes the microphone by itself once a sentence is over, or when nobody speaks.
    fn notice_the_end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (turn, start) = (self.voice.turn, Instant::now());
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let going = this.update_in(cx, |this, window, cx| {
                let Mic::Listening(recorder) = &this.voice.mic else {
                    return false;
                };
                if this.voice.turn != turn {
                    return false;
                }
                let now = recorder.hearing();
                let held = this.voice.assistant && this.assistant.pressed.is_some();
                let pause = if held { PAUSE_HELD } else { PAUSE };
                if now.spoke && now.quiet >= pause {
                    this.stop_listening(window, cx);
                    return false;
                }
                if !now.spoke && start.elapsed() >= NOBODY {
                    this.assistant_heard_nothing();
                    this.cancel_voice(cx);
                    return false;
                }
                true
            });
            if !going.unwrap_or(false) {
                break;
            }
        })
        .detach();
    }

    /// The assistant's shortcut was held while speaking and is let go now.
    pub(crate) fn done_speaking(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.voice.assistant {
            self.stop_listening(window, cx);
        }
    }

    fn stop_listening(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.voice.mic, Mic::Listening(_)) {
            return;
        }
        let Mic::Listening(recorder) = std::mem::replace(&mut self.voice.mic, Mic::Understanding)
        else {
            return;
        };
        let turn = self.voice.turn;
        let (model, language) = (self.voice.model, self.settings.text("voice_language"));
        let chat = self.current;
        let work = cx.background_spawn(async move {
            let samples = recorder.finish()?;
            voice::transcribe(model, &model_dir(), &samples, &language)
        });
        cx.spawn_in(window, async move |this, cx| {
            let heard = work.await;
            this.update_in(cx, |this, window, cx| {
                if this.voice.turn != turn {
                    return;
                }
                this.voice.mic = Mic::Off;
                match heard {
                    Ok(text) if text.is_empty() => {
                        this.voice.problem =
                            "Nothing was heard. Is the right microphone on?".into();
                        this.assistant_heard_nothing();
                    }
                    Ok(text) => this.spoken(&text, this.current == chat, window, cx),
                    Err(e) => this.voice.problem = format!("Could not understand: {e}."),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Puts what was said after what is already in the box, and sends it if the user wants that.
    fn spoken(&mut self, text: &str, same_chat: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.voice.assistant {
            if self.ask_assistant(text, window, cx) {
                self.voice.answer_in = self.assistant.chat;
            }
            return;
        }
        let written = self.chat_input.read(cx).value().to_string();
        let full = joined(&written, text);
        self.chat_input.update(cx, |s, cx| {
            s.set_value(full, window, cx);
            s.focus(window, cx);
        });
        // Not into a chat the user switched to while it was still being worked out.
        if self.settings.bool("voice_send") && same_chat {
            self.send(window, cx);
            // Only if it went out; a problem leaves the text in the box.
            if self.chat_input.read(cx).value().trim().is_empty() {
                self.voice.answer_in = self.current;
            }
        }
    }

    /// A reply is complete: read it aloud if it answers something that was said.
    pub(crate) fn reply_finished(
        &mut self,
        chat_id: i64,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let listen_again = self.assistant_replied(chat_id, text);
        let spoken = self.voice.answer_in == Some(chat_id);
        if spoken {
            self.voice.answer_in = None;
        }
        let aloud = self.settings.bool("voice_replies") && matches!(self.voice.mic, Mic::Off);
        if !spoken || !aloud {
            if listen_again {
                self.assistant_listens_again(window, cx);
            }
            return;
        }
        let (text, language) = (text.to_string(), self.settings.text("voice_language"));
        let turn = self.voice.turn;
        let start = cx.background_spawn(async move { Speech::start(&text, &language) });
        cx.spawn_in(window, async move |this, cx| {
            let started = start.await;
            let went = this.update(cx, |this, cx| {
                match started {
                    Ok(speech) if this.voice.turn == turn => this.voice.speaking = speech,
                    Ok(_) => {}
                    Err(e) => this.voice.problem = format!("Could not read the reply aloud: {e}."),
                }
                cx.notify();
            });
            // Takes the bar away once it is done.
            while went.is_ok() {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let going = this.update_in(cx, |this, window, cx| {
                    let done = this.voice.speaking.as_mut().is_none_or(|s| s.is_done());
                    if done {
                        this.voice.speaking = None;
                        if listen_again && this.voice.turn == turn {
                            this.assistant_listens_again(window, cx);
                        }
                        cx.notify();
                    }
                    !done
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn download_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (done, cancel) = (
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        self.voice.mic = Mic::Downloading {
            done: done.clone(),
            cancel: cancel.clone(),
        };
        self.voice.turn += 1;
        let (turn, model) = (self.voice.turn, self.voice.model);
        // It blocks for minutes, so it gets a thread of its own.
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let store = |bytes| done.store(bytes, Ordering::Relaxed);
            let _ = tx.send(model.download(&model_dir(), &cancel, store));
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.await.unwrap_or_else(|_| Err("it stopped".into()));
            this.update(cx, |this, cx| {
                if this.voice.turn != turn {
                    return;
                }
                this.voice.mic = Mic::Off;
                this.voice.problem = match result {
                    Ok(()) => "Ready. Press the microphone and speak.".into(),
                    Err(e) => format!("Could not get the speech model: {e}."),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        // Redraws the figure while it runs.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let going = this.update(cx, |this, cx| {
                cx.notify();
                this.voice.turn == turn && matches!(this.voice.mic, Mic::Downloading { .. })
            });
            if !going.unwrap_or(false) {
                break;
            }
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn cancel_voice(&mut self, cx: &mut Context<Self>) {
        if let Mic::Downloading { cancel, .. } = &self.voice.mic {
            cancel.store(true, Ordering::SeqCst);
        }
        self.voice.turn += 1;
        self.voice.mic = Mic::Off;
        self.voice.problem.clear();
        self.voice.quiet();
        cx.notify();
    }

    /// Says what the microphone or the voice is doing, with a way to stop it.
    pub(crate) fn voice_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // The assistant's bubble shows it then.
        if self.voice.assistant {
            return None;
        }
        let theme = cx.theme().clone();
        let shows = self.voice.shows()?;
        let button = match &self.voice.mic {
            Mic::Asking => "Not now",
            Mic::Off if self.voice.speaking.is_some() => "Stop",
            Mic::Off => "Close",
            _ => "Cancel",
        };
        let text = match &self.voice.mic {
            Mic::Listening(_) => "Listening. Press the button again when you are done.".into(),
            _ => shows.text,
        };
        let listening = matches!(self.voice.mic, Mic::Listening(_));
        let color = if listening {
            theme.danger
        } else {
            theme.primary
        };
        let asking = matches!(self.voice.mic, Mic::Asking);
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(color.opacity(0.55))
                .bg(color.opacity(0.10))
                .text_xs()
                .child(
                    Icon::new(IconName::Mic)
                        .with_size(Size::Small)
                        .text_color(color),
                )
                .child(div().flex_1().min_w(px(180.)).child(text))
                .when(asking, |d| {
                    d.child(
                        Button::new("voice-download")
                            .small()
                            .primary()
                            .label("Download")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.download_model(window, cx)),
                            ),
                    )
                })
                .child(
                    Button::new("voice-cancel")
                        .small()
                        .ghost()
                        .label(button)
                        .on_click(cx.listener(|this, _, _w, cx| this.cancel_voice(cx))),
                )
                .into_any_element(),
        )
    }
}

fn joined(written: &str, spoken: &str) -> String {
    let space = !written.is_empty() && !written.ends_with(char::is_whitespace);
    format!("{written}{}{spoken}", if space { " " } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn speech_goes_after_what_was_typed() {
        assert_eq!(joined("", "Hello."), "Hello.");
        assert_eq!(joined("Fix this:", "the bug"), "Fix this: the bug");
        assert_eq!(joined("a\n", "b"), "a\nb");
    }
}
