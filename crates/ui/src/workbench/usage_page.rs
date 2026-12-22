//! The Usage tab in Settings: per account, the current session and the weekly limits.
use super::usage_card::{limit_bar, no_figures_reason};
use super::{settings_view, AccountRow, Screen, Status, Workbench};
use crate::usage::{self, Window as Limit};
use crate::widgets;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use store::Provider;

impl Workbench {
    /// Shows Settings on the Usage tab and reads the figures again.
    pub(crate) fn open_usage_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A search would hide the tabs.
        self.settings_filter
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.settings_tab = settings_view::USAGE_TAB;
        self.screen = Screen::Settings;
        self.refresh_usage(None, window, cx);
        cx.notify();
    }

    pub(super) fn usage_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let now = usage::now();
        let fetching = !self.usage_fetching.is_empty();
        let mut page = div().flex().flex_col().gap_3().child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(
                            "Plan limits as each account's own CLI reports them. Reading them uses no tokens.",
                        ),
                )
                .child(
                    Button::new("usage-refresh")
                        .small()
                        .icon(Icon::new(IconName::RefreshCw))
                        .label(if fetching { "Reading…" } else { "Refresh" })
                        .disabled(fetching)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.refresh_usage(None, window, cx);
                            cx.notify();
                        })),
                ),
        );
        if self.accounts.is_empty() {
            return page
                .child(widgets::empty_state(
                    IconName::CircleUser,
                    "No accounts yet",
                    "Add an account to see its usage here.",
                    &theme,
                ))
                .into_any_element();
        }
        // The account in use first, then the others in their usual order.
        let mut rows: Vec<_> = self.accounts.iter().collect();
        rows.sort_by_key(|r| Some(r.account.id) != self.selected);
        for r in rows {
            page = page.child(self.usage_account_card(r, now, &theme, cx));
        }
        page.into_any_element()
    }

    fn usage_account_card(
        &self,
        r: &AccountRow,
        now: i64,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = r.account.id;
        let eff = r
            .usage
            .as_ref()
            .filter(|_| r.status == Status::Ready)
            .map(|u| usage::effective(u, now));
        let note = if self.usage_fetching.contains(&id) {
            "Reading…".to_string()
        } else {
            match (&eff, self.usage_read.get(&id)) {
                (Some(_), Some(at)) => usage::updated_label(*at, now),
                (Some(_), None) => "From an earlier session".into(),
                (None, _) => String::new(),
            }
        };
        let muted = |text: String| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let mut card = widgets::card(theme).gap_4().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(r.account.name.clone()),
                )
                .when(Some(id) == self.selected, |d| {
                    d.child(muted("in use".into()).flex_none())
                })
                .child(div().flex_1())
                .child(muted(note).flex_none()),
        );
        if let Some(eff) = eff {
            card = card
                .child(limit_block("Current session", eff.five_hour, theme))
                .child(widgets::section_label("Weekly limits", theme))
                .child(limit_block("All models", eff.seven_day, theme));
            for w in self.model_weeks.get(&id).into_iter().flatten() {
                let limit = usage::window(Some(w.percent / 100.0), w.resets_at, now);
                card = card.child(limit_block(w.name.clone(), limit, theme));
            }
            if eff.rejected {
                card = card.child(widgets::banner(
                    "Limit reached: new requests are refused until it resets.",
                    theme.danger,
                ));
            }
        } else {
            card = card.child(muted(format!("No usage shown: {}.", no_figures_reason(r))));
        }
        if r.status == Status::Ready && r.account.provider == Provider::Claude {
            card = card
                .child(widgets::section_label("Limit resets", theme))
                .child(
                    self.limit_resets_row(id, cx)
                        .unwrap_or_else(|| self.check_resets_row(id, theme, cx)),
                );
        }
        let error = self
            .usage_errors
            .get(&id)
            .filter(|_| r.status == Status::Ready && r.account.provider == Provider::Claude);
        card.children(
            error.map(|e| widgets::banner(format!("Could not read the usage: {e}"), theme.warning)),
        )
    }

    /// Shown when `/usage` listed no resets: that does not prove the account has none, so the
    /// CLI's own screen stays one click away.
    fn check_resets_row(&self, id: i64, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        "The CLI did not report any to Sennit. If you expect one, check on the CLI's own screen.",
                    ),
            )
            .child(
                Button::new(("check-limit-reset", id as usize))
                    .xsmall()
                    .label("Check in the CLI…")
                    .tooltip("Opens the CLI's /limit-reset in a terminal")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.use_limit_reset(id, window, cx);
                    })),
            )
            .into_any_element()
    }
}

/// The limit's name and reset time on the left, its bar and percentage on the right.
fn limit_block(name: impl Into<SharedString>, w: Option<Limit>, theme: &Theme) -> Div {
    let hint = match w {
        Some(Limit {
            resets_in: Some(s), ..
        }) => format!("Resets in {}", usage::fmt_duration(s)),
        Some(_) => "Reset time not reported".into(),
        None => "No current figure".into(),
    };
    div()
        .flex()
        .items_center()
        .gap_4()
        .child(
            div()
                .flex_none()
                .w(px(180.))
                .flex()
                .flex_col()
                .child(div().text_sm().child(name.into()))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(hint),
                ),
        )
        .children(w.map(|w| limit_bar(w.fraction, theme)))
        .children(w.map(|w| {
            div()
                .flex_none()
                .w(px(70.))
                .text_sm()
                .text_right()
                .text_color(theme.muted_foreground)
                .child(format!("{:.0}% used", w.fraction * 100.0))
        }))
}
