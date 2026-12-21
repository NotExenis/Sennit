//! The `/usage` card: each account's limit windows as bars, opened from the chat composer.
use super::{Status, Workbench};
use crate::usage::{self, Severity, Window as Limit};
use crate::widgets::{icon_button, section_label};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use store::Provider;

impl Workbench {
    pub(crate) fn usage_card_view(&self, now: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.usage_card {
            return None;
        }
        let theme = cx.theme().clone();
        let mut card = div()
            .flex()
            .flex_col()
            .gap_3()
            .px_3()
            .py_2p5()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().child(section_label("Usage", &theme)))
                    .child(
                        icon_button("usage-card-close", IconName::Close, "Close")
                            .xsmall()
                            .on_click(cx.listener(|this, _, _w, cx| {
                                this.usage_card = false;
                                cx.notify();
                            })),
                    ),
            );
        // The account in use first, then the others in their usual order.
        let mut rows: Vec<_> = self.accounts.iter().collect();
        rows.sort_by_key(|r| Some(r.account.id) != self.selected);
        let mut no_figures = Vec::new();
        for r in rows {
            let eff = r.usage.as_ref().map(|u| usage::effective(u, now));
            let Some(eff) = eff.filter(|_| r.status == Status::Ready) else {
                no_figures.push(r);
                continue;
            };
            let selected = Some(r.account.id) == self.selected;
            let mut block = div().flex().flex_col().gap_1p5().child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(theme.foreground)
                    .child(div().min_w_0().truncate().child(r.account.name.clone()))
                    .when(selected, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("in use"),
                        )
                    }),
            );
            block = block
                .child(limit_row("5-hour", eff.five_hour, &theme))
                .child(limit_row("7-day", eff.seven_day, &theme));
            if eff.rejected {
                block = block.child(
                    div()
                        .text_xs()
                        .text_color(theme.danger)
                        .child("Limit reached: new requests are refused until it resets."),
                );
            }
            let resets = self
                .limit_resets
                .get(&r.account.id)
                .filter(|l| !l.is_empty());
            if let Some(lines) = resets {
                let id = r.account.id;
                block = block.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .children(lines.iter().map(|l| div().child(l.clone()))),
                        )
                        .child(
                            Button::new(("use-limit-reset", id as usize))
                                .xsmall()
                                .label("Use a reset…")
                                .tooltip("Opens the CLI's /limit-reset in a terminal: pick a reset and confirm there")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.use_limit_reset(id, window, cx);
                                })),
                        ),
                );
            }
            card = card.child(block);
        }
        if !no_figures.is_empty() {
            let why = |r: &&super::AccountRow| match (r.status == Status::Ready, r.account.provider)
            {
                (false, _) => "not signed in",
                (true, Provider::Claude) => "no figures yet",
                (true, _) => "its CLI does not report limits",
            };
            let text = no_figures
                .iter()
                .map(|r| format!("{} ({})", r.account.name, why(r)))
                .collect::<Vec<_>>()
                .join(", ");
            card = card.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("No usage shown for: {text}.")),
            );
        }
        Some(card.into_any_element())
    }
}

/// "5-hour  [■■■■□□□□]  42%  resets in 2h 10m", the bar colored by how close it is to the limit.
fn limit_row(kind: &'static str, w: Option<Limit>, theme: &Theme) -> Div {
    let label = div()
        .flex_none()
        .w(px(52.))
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(kind);
    let Some(w) = w else {
        return div().flex().items_center().gap_2().child(label).child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("no current figure (the window has reset)"),
        );
    };
    let fill = match usage::level(w.fraction) {
        Severity::Ok => theme.primary,
        Severity::Warn => theme.warning,
        Severity::Critical => theme.danger,
    };
    let bar = div()
        .flex_1()
        .min_w(px(60.))
        .h(px(6.))
        .rounded_full()
        .bg(theme.border)
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(fill)
                .w(relative(w.fraction.clamp(0.0, 1.0) as f32)),
        );
    let reset = w
        .resets_in
        .map(|s| format!("resets in {}", usage::fmt_duration(s)))
        .unwrap_or_default();
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(label)
        .child(bar)
        .child(
            div()
                .flex_none()
                .w(px(36.))
                .text_xs()
                .text_color(theme.foreground)
                .child(format!("{:.0}%", w.fraction * 100.0)),
        )
        .child(
            div()
                .flex_none()
                .w(px(110.))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(reset),
        )
}
