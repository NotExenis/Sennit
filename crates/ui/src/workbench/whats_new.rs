//! The "What's new" pop-up after an update (the text is in `crate::whats_new`).
use super::Workbench;
use crate::whats_new::Notes;
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::*;

impl Workbench {
    pub(crate) fn show_whats_new(&mut self, notes: Vec<&'static Notes>, cx: &mut Context<Self>) {
        self.whats_new = notes;
        cx.notify();
    }

    pub(crate) fn view_whats_new(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let newest = self.whats_new.first()?;
        let theme = cx.theme().clone();
        let mut list = div()
            .id("whats-new-list")
            .max_h((window.viewport_size().height - px(260.)).min(px(420.)))
            .overflow_y_scroll()
            .px_4()
            .pb_3()
            .flex()
            .flex_col()
            .gap_3();
        for notes in &self.whats_new {
            if self.whats_new.len() > 1 {
                list = list.child(crate::widgets::section_label(
                    format!("Version {}", notes.version),
                    &theme,
                ));
            }
            for (title, text) in notes.items {
                list = list.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(*title),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(*text),
                        ),
                );
            }
        }
        let url = format!(
            "https://github.com/{}/releases/tag/v{}",
            crate::brand::REPO,
            newest.version
        );
        let card = div()
            .w(px(440.))
            .rounded_xl()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(
                div()
                    .px_4()
                    .pt_4()
                    .pb_3()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!(
                        "What's new in {} {}",
                        crate::brand::APP_NAME,
                        newest.version
                    )),
            )
            .child(super::with_scrollbar("whats-new-scroll", list, window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        Button::new("whats-new-all")
                            .small()
                            .ghost()
                            .label("All changes")
                            .on_click(move |_, _w, cx| cx.open_url(&url)),
                    )
                    .child(
                        Button::new("whats-new-close")
                            .small()
                            .primary()
                            .label("Got it")
                            .on_click(cx.listener(|this, _, _w, cx| {
                                this.show_whats_new(Vec::new(), cx);
                            })),
                    ),
            );
        Some(
            div()
                .id("whats-new-overlay")
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(90.))
                .bg(theme.overlay)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _w, cx| this.show_whats_new(Vec::new(), cx)),
                )
                .child(card)
                .into_any_element(),
        )
    }
}
