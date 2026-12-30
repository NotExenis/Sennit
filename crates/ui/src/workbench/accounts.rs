//! Account management: adding, signing in, status checks, removal.
use super::{AccountRow, Screen, Status, Workbench};
use crate::account_colors::{avatar, AccountColor};
use crate::bridge;
use crate::provider;
use crate::widgets;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::*;
use gpui_kit::*;
use std::path::PathBuf;
use store::Provider;

impl Workbench {
    pub(crate) fn check_all_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<(i64, Provider, PathBuf)> = self
            .accounts
            .iter()
            .map(|r| {
                (
                    r.account.id,
                    r.account.provider,
                    PathBuf::from(&r.account.dir),
                )
            })
            .collect();
        // A turn waits for this, so have it ready.
        if ids.iter().any(|(_, p, _)| *p == Provider::Claude) {
            cx.spawn(async move |_, _| bridge::run(agents::claude::probe()).await)
                .detach();
        }
        for (id, provider, dir) in ids {
            cx.spawn_in(window, async move |this, cx| {
                let ok = bridge::run(async move { provider::is_logged_in(provider, &dir).await })
                    .await
                    .unwrap_or(false);
                this.update_in(cx, |this, window, cx| {
                    this.set_status(id, ok, cx);
                    this.refresh_usage(Some(id), window, cx);
                })
                .ok();
            })
            .detach();
        }
    }

    /// Reads every ready account's real usage from the account itself (its CLI, which costs
    /// nothing; Cursor's cannot say) and replaces what was stored, reset times included. Nothing is estimated.
    pub(crate) fn refresh_usage(
        &mut self,
        only: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = crate::usage::now();
        let ids: Vec<(i64, Provider, PathBuf)> = self
            .accounts
            .iter()
            .filter(|r| r.status == Status::Ready && provider::reports_usage(r.account.provider))
            .filter(|r| only.is_none_or(|id| r.account.id == id))
            .filter(|r| !self.usage_fetching.contains(&r.account.id))
            .map(|r| {
                (
                    r.account.id,
                    r.account.provider,
                    PathBuf::from(&r.account.dir),
                )
            })
            .collect();
        for (id, provider, dir) in ids {
            self.usage_fetching.insert(id);
            self.usage_asked.insert(id, now);
            cx.spawn_in(window, async move |this, cx| {
                let res = bridge::run(async move { provider::fetch_usage(provider, &dir).await })
                    .await
                    .and_then(|r| r);
                this.update(cx, |this, cx| {
                    this.usage_fetching.remove(&id);
                    let report = match res {
                        Ok(r) => r,
                        Err(e) => {
                            this.usage_errors.insert(id, e);
                            cx.notify();
                            return;
                        }
                    };
                    this.usage_errors.remove(&id);
                    this.usage_read.insert(id, crate::usage::now());
                    this.limit_resets.insert(id, report.limit_resets);
                    this.model_weeks.insert(id, report.model_weeks);
                    let five_hour = report.session_percent.map(|p| p / 100.0);
                    let seven_day = report.week_percent.map(|p| p / 100.0);
                    // This is the account's own current answer: a status left over from an
                    // earlier turn ("allowed_warning", "rejected") no longer applies.
                    let full = report.refused
                        || [five_hour, seven_day]
                            .into_iter()
                            .flatten()
                            .any(|f| f >= 1.0);
                    let now = crate::usage::now();
                    let known = this
                        .accounts
                        .iter()
                        .find(|r| r.account.id == id)
                        .and_then(|r| r.usage.as_ref());
                    let five_hour_resets_at = crate::usage::keep_reset(
                        report.session_resets_at,
                        known.and_then(|u| u.five_hour_resets_at),
                        now,
                    );
                    let seven_day_resets_at = crate::usage::keep_reset(
                        report.week_resets_at,
                        known.and_then(|u| u.seven_day_resets_at),
                        now,
                    );
                    let rec = store::UsageRecord {
                        account_id: id,
                        five_hour,
                        seven_day,
                        five_hour_resets_at,
                        seven_day_resets_at,
                        status: if full { "rejected" } else { "allowed" }.into(),
                    };
                    let _ = this.db.set_usage(&rec);
                    if let Some(r) = this.accounts.iter_mut().find(|r| r.account.id == id) {
                        r.usage = Some(rec);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Called from the periodic tick: asks again when a window of an account has reset since it
    /// was last asked, and keeps the selected account at most a minute old. Also redraws once a
    /// minute so the reset countdowns move.
    pub(crate) fn poll_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = crate::usage::now();
        let due: Vec<i64> = self
            .accounts
            .iter()
            .filter(|r| r.status == Status::Ready && provider::reports_usage(r.account.provider))
            .filter(|r| {
                let asked = self.usage_asked.get(&r.account.id).copied().unwrap_or(0);
                let reset = r
                    .usage
                    .as_ref()
                    .is_some_and(|u| crate::usage::reset_since(u, asked, now));
                let selected_old = Some(r.account.id) == self.selected && now - asked >= 60;
                reset || selected_old
            })
            .map(|r| r.account.id)
            .collect();
        for id in due {
            self.refresh_usage(Some(id), window, cx);
        }
        if now / 60 != self.usage_minute {
            self.usage_minute = now / 60;
            cx.notify();
        }
    }

    /// Opens the account's CLI on its `/limit-reset` screen in a terminal tab: the CLI itself
    /// lists the resets, asks which one and confirms (opening the usage card reads `/usage` again).
    pub(crate) fn use_limit_reset(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.accounts.iter().find(|r| r.account.id == id) else {
            return;
        };
        let env = vec![(
            "CLAUDE_CONFIG_DIR".to_string(),
            r.account.dir.clone().into(),
        )];
        let title = format!("limit reset: {}", r.account.name);
        // The terminal is on the workbench; the button may have been pressed in Settings.
        self.screen = Screen::Workbench;
        self.run_in_terminal_with_env(
            agents::claude::limit_reset_command(),
            title,
            env,
            window,
            cx,
        );
    }

    pub(crate) fn set_status(&mut self, id: i64, ok: bool, cx: &mut Context<Self>) {
        if let Some(r) = self.accounts.iter_mut().find(|r| r.account.id == id) {
            r.status = if ok { Status::Ready } else { Status::SignedOut };
        }
        if ok && self.selected.is_none() {
            self.selected = Some(id);
        }
        cx.notify();
    }

    pub(crate) fn add_account(
        &mut self,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.name_input.read(cx).value().trim().to_string();
        if name.is_empty() || self.busy_login.is_some() {
            return;
        }
        if provider::single_account_only(provider)
            && self.accounts.iter().any(|r| r.account.provider == provider)
        {
            self.notice = format!(
                "{} keeps its login machine-wide, so only one {} account can be added.",
                provider.label(),
                provider.label()
            );
            cx.notify();
            return;
        }
        let dir = self.root.join("accounts").join(unique_dir_name(&name));
        match self.db.add_account(&name, provider, &dir.to_string_lossy()) {
            Ok(account) => {
                self.name_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.notice.clear();
                let id = account.id;
                self.accounts.push(AccountRow {
                    account,
                    status: Status::SignedOut,
                    usage: None,
                });
                self.login(id, window, cx);
            }
            Err(e) => self.notice = format!("Could not add account: {e}"),
        }
        cx.notify();
    }

    /// Runs the CLI's browser login for an account, then re-checks its status.
    pub(crate) fn login(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy_login.is_some() {
            return;
        }
        let Some(row) = self.accounts.iter().find(|r| r.account.id == id) else {
            return;
        };
        self.busy_login = Some(row.account.name.clone());
        let dir = PathBuf::from(&row.account.dir);
        let provider = row.account.provider;
        cx.spawn_in(window, async move |this, cx| {
            let res = bridge::run(async move { provider::login(provider, &dir).await })
                .await
                .and_then(|r| r);
            this.update(cx, |this, cx| {
                this.busy_login = None;
                match res {
                    Ok(ok) => this.set_status(id, ok, cx),
                    Err(e) => {
                        this.set_status(id, false, cx);
                        this.notice = e;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn remove_account(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.runs.values().any(|r| r.account.id == id) {
            self.notice =
                "Stop the replies running on this account before removing its account.".into();
            cx.notify();
            return;
        }
        if self.db.remove_account(id).is_ok() {
            // The next account may get the same id.
            self.account_colors.set(&self.db, id, None);
            if let Some(i) = self.accounts.iter().position(|r| r.account.id == id) {
                let _ = std::fs::remove_dir_all(&self.accounts[i].account.dir);
                self.accounts.remove(i);
            }
            if self.selected == Some(id) {
                self.selected = None;
            }
            self.reload_messages();
        }
        cx.notify();
    }

    /// The account's circle on the Accounts page; a click offers colors for it.
    fn avatar_button(&self, id: i64, name: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let now = self.account_colors.get(id);
        let shown = now.map_or(theme.primary, |c| c.of(theme));
        let choices: Vec<_> = AccountColor::ALL.map(|c| (c, c.of(theme))).into();
        let me = cx.entity().downgrade();
        Button::new(("account-color", id as usize))
            .ghost()
            .compact()
            .rounded(px(16.))
            .size(px(32.))
            .p_0()
            .tooltip("Choose a color for this account")
            .child(avatar(name, shown, px(32.)))
            .dropdown_menu(move |menu, _w, _cx| {
                let pick = |color: Option<AccountColor>| {
                    let me = me.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        me.update(cx, |this, cx| {
                            this.account_colors.set(&this.db, id, color);
                            cx.notify();
                        })
                        .ok();
                    }
                };
                let none = PopupMenuItem::new("No color of its own")
                    .checked(now.is_none())
                    .on_click(pick(None));
                let menu = menu.check_side(Side::Right).item(none).separator();
                choices.iter().fold(menu, |menu, (color, shown)| {
                    menu.item(
                        PopupMenuItem::new(color.label())
                            .icon(Icon::new(IconName::User).text_color(*shown))
                            .checked(now == Some(*color))
                            .on_click(pick(Some(*color))),
                    )
                })
            })
            .into_any_element()
    }

    pub(crate) fn view_accounts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut list = div().flex().flex_col().gap_2();
        if self.accounts.is_empty() {
            list = list.child(widgets::empty_state(
                IconName::CircleUser,
                "No accounts yet",
                "Add one below. Each account signs in through its own isolated CLI folder.",
                &theme,
            ));
        }
        for r in &self.accounts {
            let id = r.account.id;
            let (label, color) = match r.status {
                Status::Checking => ("Checking…", theme.muted_foreground),
                Status::Ready => ("Ready", theme.success),
                Status::SignedOut => ("Signed out", theme.warning),
            };
            let mut row = widgets::card(&theme)
                .flex_row()
                .items_center()
                .gap_3()
                .child(self.avatar_button(id, &r.account.name, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .truncate()
                                .child(r.account.name.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_xs()
                                .text_color(color)
                                .child(widgets::dot(color))
                                .child(format!("{} · {label}", r.account.provider.label())),
                        ),
                );
            if r.status == Status::SignedOut && self.busy_login.is_none() {
                row = row.child(
                    Button::new(("signin", id as usize))
                        .small()
                        .primary()
                        .label("Sign in")
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.login(id, window, cx)),
                        ),
                );
            }
            row = row.child(
                widgets::icon_button(("remove", id as usize), IconName::Trash, "Remove account")
                    .on_click(cx.listener(move |this, _, _w, cx| this.remove_account(id, cx))),
            );
            list = list.child(row);
        }

        let can_add = self.busy_login.is_none();
        let mut page = div()
            .w_full()
            .max_w(px(720.))
            .flex()
            .flex_col()
            .gap_5()
            .p_8()
            .child(widgets::page_header(
                "Accounts",
                "Accounts sign in through the official Claude, Cursor or OpenAI Codex CLI. Passwords and tokens never pass through this app. Cursor keeps one machine-wide login, so only one Cursor account can be added.",
                widgets::icon_button("back", IconName::X, "Close").on_click(cx.listener(
                    |this, _, _w, cx| {
                        this.screen = Screen::Workbench;
                        cx.notify();
                    },
                )),
                &theme,
            ))
            .child(list)
            .child(
                widgets::card(&theme)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Add an account"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.name_input)))
                            .child(
                                Button::new("add")
                                    .primary()
                                    .icon(Icon::new(IconName::Plus))
                                    .label("Claude")
                                    .disabled(!can_add)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_account(Provider::Claude, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("add-cursor")
                                    .icon(Icon::new(IconName::Plus))
                                    .label("Cursor")
                                    .disabled(!can_add || !agents::cursor::supported())
                                    .tooltip(if agents::cursor::supported() {
                                        "Add a Cursor account"
                                    } else {
                                        "Cursor's command-line tool is not available on Windows"
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_account(Provider::Cursor, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("add-codex")
                                    .icon(Icon::new(IconName::Plus))
                                    .label("OpenAI")
                                    .disabled(!can_add)
                                    .tooltip("Add a ChatGPT account (signs in through OpenAI's Codex CLI)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_account(Provider::Codex, window, cx)
                                    })),
                            ),
                    ),
            );
        if let Some(name) = &self.busy_login {
            page = page.child(widgets::banner(
                format!("Finish signing in to “{name}” in your browser…"),
                theme.info,
            ));
        }
        let _ = window;
        div()
            .id("accounts-page")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(page)
    }
}

fn unique_dir_name(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{slug}-{ts}")
}
