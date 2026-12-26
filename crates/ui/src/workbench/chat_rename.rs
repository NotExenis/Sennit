//! Renaming a chat in the chat list: its row becomes a text box. Also the row's right-click menu.
use super::Workbench;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Longest name kept, in characters.
const MAX_NAME: usize = 200;

/// The chat whose name is being edited.
pub(crate) struct Renaming {
    pub chat: i64,
    input: Entity<InputState>,
    _events: Subscription,
}

/// A typed name as it is stored: one line, no stray spaces. `None` when nothing is left.
fn clean_name(text: &str) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = line.chars().take(MAX_NAME).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_string())
}

pub(crate) fn chat_menu(menu: PopupMenu, id: i64, me: &WeakEntity<Workbench>) -> PopupMenu {
    let (rename, delete) = (me.clone(), me.clone());
    menu.item(
        PopupMenuItem::new("Rename…")
            .icon(Icon::new(IconName::Pencil))
            .on_click(move |_, window, cx| {
                rename
                    .update(cx, |this, cx| this.begin_chat_rename(id, window, cx))
                    .ok();
            }),
    )
    .separator()
    .item(
        PopupMenuItem::new("Delete chat")
            .icon(Icon::new(IconName::Trash))
            .on_click(move |_, window, cx| {
                delete
                    .update(cx, |this, cx| this.delete_chat(id, window, cx))
                    .ok();
            }),
    )
}

impl Workbench {
    pub(crate) fn begin_chat_rename(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One still open is saved, as when clicking away from it.
        self.finish_chat_rename(cx);
        let title = self.chat_title(id);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        let events = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _w, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.finish_chat_rename(cx);
            }
        });
        self.renaming = Some(Renaming {
            chat: id,
            input: input.clone(),
            _events: events,
        });
        // After the click or the menu that started this is done with the focus.
        window.defer(cx, move |window, cx| {
            input.update(cx, |s, cx| {
                s.focus(window, cx);
                let all = 0..s.value().len();
                s.set_selections(vec![(all, false)], cx);
            });
        });
        cx.notify();
    }

    /// Saves the name being typed. An empty one leaves the chat as it was.
    fn finish_chat_rename(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.renaming.take() else {
            return;
        };
        cx.notify();
        let Some(name) = clean_name(&r.input.read(cx).value()) else {
            return;
        };
        if name == self.chat_title(r.chat) {
            return;
        }
        if let Err(e) = self.db.rename_chat(r.chat, &name) {
            self.notice = format!("Could not rename the chat: {e}");
            return;
        }
        if let Some(t) = self.open_chats.iter_mut().find(|t| t.id == Some(r.chat)) {
            t.title = name;
        }
        self.refresh_chats(cx);
    }

    /// The row of `chat` while its name is being edited.
    pub(crate) fn view_chat_rename(
        &self,
        chat: &store::Chat,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let r = self.renaming.as_ref().filter(|r| r.chat == chat.id)?;
        let is_sub = chat.parent.is_some();
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(if is_sub { 28. } else { 32. }))
                .when(is_sub, |d| d.ml_4())
                .capture_action(cx.listener(|this, _: &Escape, _w, cx| {
                    this.renaming = None;
                    cx.notify();
                }))
                // Most of the window takes no focus, so a click there gives no `Blur`.
                .on_mouse_down_out(cx.listener(|this, _, _w, cx| this.finish_chat_rename(cx)))
                .child(Input::new(&r.input).small())
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn names_are_one_clean_line() {
        assert_eq!(clean_name("  a\n b\t c ").as_deref(), Some("a b c"));
        assert_eq!(clean_name(" \n "), None);
        let long = clean_name(&"é".repeat(500)).unwrap();
        assert_eq!(long.chars().count(), MAX_NAME);
    }
}
