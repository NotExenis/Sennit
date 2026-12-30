//! The log of the program in the pane.
use super::super::Workbench;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

impl Workbench {
    pub(super) fn show_pane_log(&mut self, on: bool, cx: &mut Context<Self>) {
        self.panes.programs.log = on;
        self.panes.programs.log_scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Nothing while the program itself is shown.
    pub(super) fn view_pane_log(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let programs = &self.panes.programs;
        let running = self.panes.running.as_ref().filter(|_| programs.log)?;
        let scroll = &programs.log_scroll;
        // New lines stay in view, unless the user scrolled up.
        if scroll.max_offset().y + scroll.offset().y < px(8.) {
            scroll.scroll_to_bottom();
        }
        let text = running
            .log
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .child(div().flex_1().text_sm().child("Log"))
            .child(
                Button::new("pane-log-copy")
                    .small()
                    .icon(Icon::new(IconName::Copy))
                    .label("Copy")
                    .disabled(text.is_empty())
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                    }),
            )
            .child(
                Button::new("pane-log-close")
                    .small()
                    .label("Close")
                    .on_click(cx.listener(|this, _, _, cx| this.show_pane_log(false, cx))),
            );
        let lines = running
            .log
            .iter()
            .map(|l| div().min_w_0().child(l.clone()))
            .collect::<Vec<_>>();
        let quiet = lines.is_empty();
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(bar)
                .child(
                    div()
                        .id("pane-log")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                        .px_3()
                        .pb_3()
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .when(quiet, |d| {
                            d.text_color(theme.muted_foreground)
                                .child("The program has not logged anything.")
                        })
                        .children(lines),
                )
                .into_any_element(),
        )
    }
}
