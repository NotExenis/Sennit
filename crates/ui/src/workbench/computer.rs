//! "Use my computer": lets Claude see the screens and use the mouse and keyboard in one chat (the
//! `desktop` crate does the work, in a process of its own that Claude talks to). There is one mouse,
//! so one chat has it at a time. Off by default and never saved: a restart turns it off.
use super::Workbench;
use crate::widgets::icon_button;
use agents::mcp::{McpServer, Transport};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::{Size, *};
use gpui_kit::*;
use std::path::PathBuf;
use store::Provider;

/// The argument that makes this program the MCP server instead of the editor.
pub(crate) const SERVER_ARG: &str = "--computer-server";

/// A chat, or the new one nothing was sent in yet.
type Chat = Option<i64>;

#[derive(Default)]
pub(crate) struct Computer {
    /// The chat that may use the computer.
    chat: Option<Chat>,
    /// The chat whose user is being asked.
    asking: Option<Chat>,
}

impl Computer {
    pub fn allowed(&self, chat: Chat) -> bool {
        self.chat == Some(chat)
    }

    /// The new chat got its first message, and with it an id.
    pub fn keep_new_chat(&mut self, id: i64) {
        for c in [&mut self.chat, &mut self.asking] {
            if *c == Some(None) {
                *c = Some(Some(id));
            }
        }
    }

    pub fn forget(&mut self, id: i64) {
        for c in [&mut self.chat, &mut self.asking] {
            if *c == Some(Some(id)) {
                *c = None;
            }
        }
    }
}

/// How Claude starts the server: this program again.
pub(crate) fn server() -> Option<McpServer> {
    server_from(std::path::Path::new("/.flatpak-info").exists())
}

/// How the app itself starts the server, for the quick assistant.
pub(crate) fn own_server() -> Option<McpServer> {
    server_from(false)
}

fn server_from(outside: bool) -> Option<McpServer> {
    let dir = super::data_root().join("computer");
    let (command, mut args) = if outside {
        // Claude runs outside the sandbox, where the program has no path.
        let id = std::env::var("FLATPAK_ID").ok()?;
        let args = ["run", "--command=sennit", &id].map(str::to_owned);
        ("flatpak".to_string(), args.to_vec())
    } else {
        (own_path(std::env::current_exe().ok()?), Vec::new())
    };
    args.push(SERVER_ARG.into());
    args.push(dir.to_string_lossy().into_owned());
    Some(McpServer {
        name: desktop::SERVER_NAME.into(),
        transport: Transport::Stdio {
            command,
            args,
            env: Vec::new(),
        },
        enabled: true,
        trusted: true,
    })
}

/// Linux adds a note to the path once an update replaced the file; the new one is just as good.
fn own_path(exe: PathBuf) -> String {
    let path = exe.to_string_lossy();
    path.strip_suffix(" (deleted)").unwrap_or(&path).to_string()
}

impl Workbench {
    /// Claude may use the computer in this chat's next turn.
    pub(crate) fn computer_on(&self, chat_id: i64, provider: Provider) -> bool {
        provider == Provider::Claude && self.computer.allowed(Some(chat_id))
    }

    pub(crate) fn computer_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.provider_of(self.selected) != Some(Provider::Claude) {
            return None;
        }
        let on = self.computer.allowed(self.current);
        let tip = if on {
            "Claude may use this computer. Click to turn it off"
        } else {
            "Let Claude see the screen and use the mouse and keyboard in this chat"
        };
        let button = icon_button("use-computer", IconName::Monitor, tip)
            .flex_none()
            .selected(on)
            .on_click(cx.listener(|this, _, _w, cx| this.computer_clicked(cx)));
        Some(button.into_any_element())
    }

    fn computer_clicked(&mut self, cx: &mut Context<Self>) {
        if self.computer.allowed(self.current) {
            self.computer_off(cx);
        } else if self.computer.asking == Some(self.current) {
            self.computer.asking = None;
        } else {
            self.computer.asking = Some(self.current);
        }
        cx.notify();
    }

    fn allow_computer(&mut self, cx: &mut Context<Self>) {
        self.computer.asking = None;
        self.give_computer(self.current, cx);
    }

    pub(crate) fn give_computer(&mut self, chat: Chat, cx: &mut Context<Self>) {
        // Taking the mouse away from a chat that is using it ends that reply.
        self.computer_off(cx);
        self.computer.chat = Some(chat);
        cx.notify();
    }

    /// Takes the computer back. A reply that can use it is stopped at once.
    pub(crate) fn computer_off(&mut self, cx: &mut Context<Self>) {
        if let Some(Some(id)) = self.computer.chat.take() {
            if self.assistant.chat == Some(id) {
                self.assistant.allowed = false;
                // Nothing of it keeps holding the mouse.
                self.assistant.pilot.rest();
            }
            if self.runs.get(&id).is_some_and(|r| r.setup.computer) {
                self.stop_chat(id, cx);
            }
        }
        cx.notify();
    }

    /// Asks before turning it on, and keeps showing that it is on, also from other chats.
    pub(crate) fn computer_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let bar = |color: Hsla| {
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
                    Icon::new(IconName::Monitor)
                        .with_size(Size::Small)
                        .text_color(color),
                )
        };
        let text = |t: &str| div().flex_1().min_w(px(180.)).child(t.to_string());
        if self.computer.asking == Some(self.current) {
            let mut warning = "Let Claude use this computer in this chat? It sees everything on \
                your screens and clicks and types without asking each time, until you turn it off. \
                Close what it should not see. Text on a page can try to mislead it, so stay nearby."
                .to_string();
            if self.computer.chat.is_some() {
                warning.push_str(" The chat that has it now loses it, and its reply stops.");
            }
            return Some(
                bar(theme.warning)
                    .child(text(&warning))
                    .child(
                        Button::new("computer-allow")
                            .small()
                            .primary()
                            .label("Allow in this chat")
                            .on_click(cx.listener(|this, _, _w, cx| this.allow_computer(cx))),
                    )
                    .child(
                        Button::new("computer-cancel")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _w, cx| {
                                this.computer.asking = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        let chat = self.computer.chat?;
        let run = chat.and_then(|id| self.runs.get(&id));
        let here = chat == self.current;
        let working = run.is_some_and(|r| r.setup.computer && !r.waiting);
        let state = match (here, working) {
            (true, true) => "Claude is using this computer.",
            (true, false) if run.is_some() => {
                "Claude may use this computer from its next reply on."
            }
            (true, false) => "Claude may use this computer in this chat.",
            (false, true) => "Claude is using this computer in another chat.",
            (false, false) => "Claude may use this computer in another chat.",
        };
        let label = if working { "Stop" } else { "Turn off" };
        let off = Button::new("computer-off").small().label(label);
        let off = if working { off.danger() } else { off.outline() };
        Some(
            bar(if working { theme.danger } else { theme.warning })
                .child(text(state))
                .child(off.on_click(cx.listener(|this, _, _w, cx| this.computer_off(cx))))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn one_chat_has_it_and_a_new_chat_keeps_it() {
        let mut c = Computer::default();
        assert!(!c.allowed(None) && !c.allowed(Some(1)));
        c.chat = Some(None);
        c.keep_new_chat(7);
        assert!(c.allowed(Some(7)) && !c.allowed(None));
        c.keep_new_chat(8);
        assert!(c.allowed(Some(7)));
        c.forget(8);
        assert!(c.allowed(Some(7)));
        c.forget(7);
        assert!(!c.allowed(Some(7)));
    }

    #[core::prelude::v1::test]
    fn the_server_is_this_program() {
        let s = server().unwrap();
        assert!(agents::mcp::validate(&s).is_ok());
        assert_eq!(own_path("/opt/sennit (deleted)".into()), "/opt/sennit");
        assert_eq!(own_path("/opt/sennit".into()), "/opt/sennit");
    }
}
