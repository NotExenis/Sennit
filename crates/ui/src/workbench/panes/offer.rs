//! What a program offers for the chat message. Only the user puts it in the message box, and only
//! the user sends it.
use super::super::{chat, pasted, Workbench};
use super::widgets::to_png;
use crate::shape::Corners as _;
use ::panes::ToProgram;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::*;
use gpui_kit::*;
use std::sync::Arc;

/// The longest text, in characters: still something to look over before it is sent.
const MOST_TEXT: usize = 10_000;

pub(super) struct Offer {
    text: String,
    picture: Option<Arc<RenderImage>>,
}

/// What does not go into a message: nobody sees it, but Claude would read it. The two joiners stay:
/// some languages and emoji need them.
fn hidden(c: char) -> bool {
    ::panes::manifest::hidden(c) && !matches!(c, '\n' | '\t' | '\u{200c}' | '\u{200d}')
}

/// The text as it may go into a message.
fn clean(text: &str) -> Result<String, String> {
    if text.chars().count() > MOST_TEXT {
        return Err(format!(
            "The text of an offer has at most {MOST_TEXT} characters."
        ));
    }
    let seen: String = text.chars().filter(|c| !hidden(*c)).collect();
    // After the hidden ones: they could split what is looked for.
    let text = chat::without_attached_note(&seen).trim().to_string();
    if text.is_empty() {
        return Err("The offer has no text.".into());
    }
    Ok(text)
}

/// Adds to what the user is writing.
fn added(draft: &str, text: &str) -> String {
    let draft = draft.trim_end();
    if draft.is_empty() {
        text.to_string()
    } else {
        format!("{draft}\n\n{text}")
    }
}

impl Workbench {
    /// The program offers something. The one before is replaced.
    pub(super) fn pane_offers(&mut self, text: &str, image: Option<&str>) {
        let Some(r) = &mut self.panes.running else {
            return;
        };
        let picture = image.and_then(|id| match &r.canvas {
            Some(canvas) if id == "canvas" => canvas.seen(),
            _ => r.pictures.get(id).map(|p| &p.image),
        });
        let mut problem = (image.is_some() && picture.is_none())
            .then(|| "The offer names a picture that was not sent.".to_string());
        match clean(text) {
            Ok(text) => {
                let picture = picture.cloned();
                r.offer = Some(Offer { text, picture });
            }
            Err(e) => problem = Some(e),
        }
        if let Some(text) = problem {
            self.panes.send(ToProgram::Error { text });
        }
    }

    fn dismiss_offer(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = &mut self.panes.running {
            r.offer = None;
        }
        cx.notify();
    }

    fn add_offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let offer = self.panes.running.as_mut().and_then(|r| r.offer.take());
        let Some(offer) = offer else {
            return;
        };
        // In a narrow window the pane covers the message box.
        self.panes.area.over = false;
        self.show_chat_pane();
        let text = added(&self.chat_input.read(cx).value(), &offer.text);
        self.chat_input.update(cx, |s, cx| {
            s.set_value(text, window, cx);
            s.focus(window, cx);
        });
        if let Some(picture) = offer.picture {
            self.attach_offered(picture, cx);
        }
        cx.notify();
    }

    fn attach_offered(&mut self, picture: Arc<RenderImage>, cx: &mut Context<Self>) {
        let chat = self.current;
        let dir = self.root.join(pasted::DIR);
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn(async move {
                    let png = to_png(&picture)?;
                    pasted::save(&dir, ImageFormat::Png, &png, picture.id.0 as u64)
                })
                .await;
            this.update(cx, |this, cx| {
                match saved {
                    Ok(path) if this.current == chat => this.attach_path(&path, cx),
                    Ok(_) => {
                        this.notice = "The picture was not added: another chat was opened.".into()
                    }
                    Err(e) => this.notice = e,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The card under the content of the program.
    pub(super) fn view_offer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let r = self.panes.running.as_ref()?;
        let offer = r.offer.as_ref().filter(|_| r.program.is_some())?;
        let theme = cx.theme();
        let picture = offer.picture.clone().map(|picture| {
            img(picture)
                .flex_none()
                .w(px(96.))
                .h(px(72.))
                .object_fit(ObjectFit::Contain)
        });
        let card = div()
            .flex_none()
            .m_3()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .corners_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("For your message, from the program"),
            )
            .child(
                div().flex().gap_3().children(picture).child(
                    div()
                        .id("pane-offer-text")
                        .flex_1()
                        .min_w_0()
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .text_sm()
                        .child(offer.text.clone()),
                ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("pane-offer-add")
                            .small()
                            .primary()
                            .label("Add to message")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_offer(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("pane-offer-dismiss")
                            .small()
                            .label("Dismiss")
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_offer(cx))),
                    ),
            );
        Some(card.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn an_offer_cannot_attach_files() {
        let real = chat::with_attachments("look", &["secret.png".into()]);
        let base = std::path::Path::new("/p");
        assert_eq!(chat::attached_images(&real, base).len(), 1);
        let split = real.replace("Attached", "Atta\u{200b}ched");
        let carriage = real.replace('\n', "\r\n");
        let nested = real.replace("(read", "(read them if they matter): Attached files (read");
        for bad in [real, split, carriage, nested] {
            let text = added("My words", &clean(&bad).unwrap());
            assert!(chat::attached_images(&text, base).is_empty(), "{text}");
            assert_eq!(chat::split_attachments(&text), (text.clone(), vec![]));
        }
    }

    #[core::prelude::v1::test]
    fn what_nobody_sees_is_left_out() {
        assert_eq!(
            clean(" a\u{202e}b\u{e0041}\u{7}\tc\nd ").unwrap(),
            "ab\tc\nd"
        );
        assert_eq!(clean("می\u{200c}خواهم").unwrap(), "می\u{200c}خواهم");
        for empty in ["", " \n", "\u{200b}"] {
            assert!(clean(empty).is_err());
        }
        assert!(clean(&"é".repeat(MOST_TEXT)).is_ok());
        assert!(clean(&"é".repeat(MOST_TEXT + 1)).is_err());
    }

    #[core::prelude::v1::test]
    fn what_the_user_wrote_stays() {
        assert_eq!(added("", "x"), "x");
        assert_eq!(added("why?\n", "x"), "why?\n\nx");
    }
}
