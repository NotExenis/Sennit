use super::chat::Approval;
use super::fs_ops::DraggedPath;
use super::{Status, Workbench};
use crate::disk_changes::Kind;
use crate::layout::Panel;
use crate::shape::Corners as _;
use crate::usage::{self, Severity};
use crate::widgets::{banner, chip, empty_state, icon_button};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Up to this many changed files show their diffs unasked in the Agent view.
const PANE_DIFFS: usize = 5;

impl Workbench {
    pub(crate) fn view_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let now = usage::now();
        let streaming = self.run_here();

        let center: AnyElement = if self.messages.is_empty() && streaming.is_none() {
            let hint = if self.accounts.is_empty() {
                "Add an account on the Accounts page to begin."
            } else {
                "Ask about your code, or type / to use a skill. Pick the account below."
            };
            empty_state(IconName::Sparkles, "Start a conversation", hint, &theme).into_any_element()
        } else {
            // The log is its own view, reused as-is until something it shows changes.
            self.chat_log
                .clone()
                .cached(StyleRefinement::default().flex_1().min_h_0())
                .into_any_element()
        };

        // ---- header ----
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(px(40.))
            .pr_2()
            .border_b_1()
            .border_color(theme.border)
            // The Agent view lists the chats beside it already.
            .child(
                if self.agent_view.active && self.rail_shows(super::SidebarMode::Chats) {
                    let title = self.current.map_or_else(
                        || super::chat_tabs::NEW_CHAT.into(),
                        |id| self.chat_title(id),
                    );
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .pl_4()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title)
                        .into_any_element()
                } else {
                    self.chat_tab_bar(cx)
                },
            )
            .children((!self.messages.is_empty()).then(|| {
                icon_button("header-find", IconName::Search, "Search in this chat")
                    .on_click(cx.listener(|this, _, window, cx| this.find_in_chat(window, cx)))
            }))
            .children((!self.messages.is_empty()).then(|| {
                icon_button(
                    "header-export",
                    IconName::Download,
                    "Export chat as Markdown",
                )
                .on_click(cx.listener(|this, _, window, cx| this.export_chat(window, cx)))
            }))
            .child(
                icon_button("header-new-chat", IconName::Plus, "New chat")
                    .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
            );

        // ---- account picker ----
        let selected = self.selected;
        let mut picker = div().w_full().flex().flex_wrap().items_center().gap_1();
        let own = |id| self.account_colors.get(id).map(|c| c.of(&theme));
        let picked_color = selected.and_then(own);
        let ready: Vec<(i64, String, Option<Hsla>)> = self
            .accounts
            .iter()
            .filter(|r| r.status == Status::Ready)
            .map(|r| (r.account.id, r.account.name.clone(), own(r.account.id)))
            .collect();
        let quiet = theme.muted_foreground;
        let any_ready = !ready.is_empty();
        if any_ready {
            picker = picker.child(self.mode_picker(cx));
            let current = ready
                .iter()
                .find(|(id, ..)| Some(*id) == self.selected)
                .map_or_else(
                    || "Choose an account".to_string(),
                    |(_, n, _)| short_name(n),
                );
            let me = cx.entity().downgrade();
            picker = picker.child(
                Button::new("account-picker")
                    .small()
                    .ghost()
                    .icon(
                        Icon::new(IconName::User)
                            .when_some(picked_color, |icon, c| icon.text_color(c)),
                    )
                    .label(current)
                    .dropdown_caret(true)
                    .tooltip("Account used for this chat (each chat has its own)")
                    .dropdown_menu(move |mut menu, _w, _cx| {
                        // With colors, the icon takes the place of the check mark.
                        let colored = ready.iter().any(|(.., color)| color.is_some());
                        if colored {
                            menu = menu.check_side(Side::Right);
                        }
                        for (id, name, color) in &ready {
                            let (me, id) = (me.clone(), *id);
                            menu = menu.item(
                                PopupMenuItem::new(name.clone())
                                    .when(colored, |item| {
                                        item.icon(
                                            Icon::new(IconName::User)
                                                .text_color(color.unwrap_or(quiet)),
                                        )
                                    })
                                    .checked(Some(id) == selected)
                                    .on_click(move |_, _window, cx| {
                                        me.update(cx, |this, cx| this.pick_account(id, cx)).ok();
                                    }),
                            );
                        }
                        menu
                    }),
            );
        }
        let provider = self
            .accounts
            .iter()
            .find(|r| Some(r.account.id) == self.selected && r.status == Status::Ready)
            .map(|r| r.account.provider);
        if let Some(p) = provider {
            let model = match self.model_label(p) {
                l if l == "Default" => "Default model".to_string(),
                l => l,
            };
            picker = picker.child(
                Button::new("model-picker")
                    .small()
                    .ghost()
                    .label(model)
                    .dropdown_caret(true)
                    .tooltip("Model used for this chat")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_model_picker(p, window, cx)
                    })),
            );
            let levels = super::models::efforts(p);
            if !levels.is_empty() {
                let current = self.choice_for(self.current, p).effort;
                let me = cx.entity().downgrade();
                picker = picker.child(
                    Button::new("effort-picker")
                        .small()
                        .ghost()
                        .label(format!(
                            "Effort: {}",
                            super::models::effort_label(current.as_deref())
                        ))
                        .dropdown_caret(true)
                        .tooltip("How much the model thinks before answering")
                        .dropdown_menu(move |mut menu, _w, _cx| {
                            let options =
                                std::iter::once(None).chain(levels.iter().map(|l| Some(*l)));
                            for level in options {
                                let me = me.clone();
                                let pick = level.map(str::to_owned);
                                menu = menu.item(
                                    PopupMenuItem::new(super::models::effort_label(level))
                                        .checked(current.as_deref() == level)
                                        .on_click(move |_, _window, cx| {
                                            let pick = pick.clone();
                                            me.update(cx, |this, cx| this.pick_effort(p, pick, cx))
                                                .ok();
                                        }),
                                );
                            }
                            menu
                        }),
                );
            }
        }
        if !any_ready {
            picker = picker.child(
                // A whole line of its own, so the text wraps instead of running under
                // the send button in a narrow panel.
                div()
                    .w_full()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No signed-in account. Open Accounts to add one."),
            );
        }
        // Usage shares the line of the buttons, so it is short: only the percentages, and one that
        // does not fit is left out. The status bar and hovering tell when they reset; clicking
        // opens the `/usage` card.
        let mut used = div()
            .flex()
            .flex_1()
            .flex_wrap()
            .justify_end()
            .min_w_0()
            .h_4()
            .overflow_hidden()
            .gap_x_2();
        if let Some(eff) = self.selected.and_then(|id| self.status_label(id, now)) {
            let tip = SharedString::from(format!(
                "{}\nClick or type /usage for all accounts.",
                eff.details()
            ));
            for (i, part) in eff
                .short_label()
                .split(" · ")
                .filter(|p| !p.is_empty())
                .enumerate()
            {
                let tip = tip.clone();
                used = used.child(
                    div()
                        .id(("usage-part", i))
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .cursor_pointer()
                        .hover(|d| d.text_color(theme.foreground))
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                .build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.usage_card = !this.usage_card;
                            if this.usage_card {
                                this.refresh_usage(None, window, cx);
                            }
                            cx.notify();
                        }))
                        .child(part.to_string()),
                );
            }
        }

        // ---- composer ----
        let running = self.run_here();
        let action = if let Some(run) = running {
            let typed = !self.chat_input.read(cx).value().trim().is_empty();
            let now_tip = if run.input.is_some() {
                "Send now: the agent reads it at its next step (Ctrl+Enter)"
            } else {
                "Send now: stops this reply and sends it (Ctrl+Enter)"
            };
            div()
                .flex()
                .items_center()
                .gap_1()
                .when(typed, |d| {
                    d.child(
                        Button::new("queue")
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::Plus))
                            .tooltip("Queue: sent when this reply finishes (Enter)")
                            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                    )
                    .child(
                        Button::new("send-now")
                            .primary()
                            .small()
                            .icon(Icon::new(IconName::ArrowUp))
                            .tooltip(now_tip)
                            .on_click(cx.listener(|this, _, window, cx| this.send_now(window, cx))),
                    )
                })
                .child(
                    Button::new("stop")
                        .danger()
                        .small()
                        .icon(Icon::new(IconName::Square))
                        .tooltip(if run.waiting {
                            "Stop what runs in the background"
                        } else {
                            "Stop"
                        })
                        .on_click(cx.listener(|this, _, _w, cx| this.stop(cx))),
                )
                .into_any_element()
        } else {
            Button::new("send")
                .primary()
                .small()
                .icon(Icon::new(IconName::ArrowUp))
                .tooltip("Send (Enter)")
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
                .into_any_element()
        };
        let attach_base = self.shown_chat_dir();
        let attach_chips = (!self.attachments.is_empty()).then(|| {
            let mut row = div().flex().flex_wrap().items_center().gap_1p5();
            for (i, a) in self.attachments.iter().enumerate() {
                let name = a.clone();
                let path = attach_base.join(a);
                // One on a server cannot be shown from here.
                if agents::images::is_image(&path) && path.is_file() {
                    let label = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| a.clone());
                    row = row.child(
                        div()
                            .id(("attach-img", i))
                            .relative()
                            .size(px(56.))
                            .corners_md()
                            .overflow_hidden()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.background)
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(label.clone())
                                    .build(window, cx)
                            })
                            .child(img(path).size_full().object_fit(ObjectFit::Cover))
                            .child(div().absolute().top_0().right_0().child(
                                icon_button(("attach-x", i), IconName::X, "Remove").on_click(
                                    cx.listener(move |this, _, _w, cx| {
                                        this.attachments.retain(|x| *x != name);
                                        cx.notify();
                                    }),
                                ),
                            )),
                    );
                    continue;
                }
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .h(px(24.))
                        .pl_2()
                        .pr_0p5()
                        .rounded_full()
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .child(Icon::new(IconName::Paperclip).with_size(Size::XSmall))
                        .child({
                            // From outside the project the name says more than a cut-off path.
                            let far = std::path::Path::new(a).is_absolute();
                            let label = if far {
                                super::files::file_name(&path)
                            } else {
                                a.clone()
                            };
                            let whole = SharedString::from(a.clone());
                            div()
                                .id(("attach-name", i))
                                .max_w(px(220.))
                                .truncate()
                                .when(far, |d| {
                                    d.tooltip(move |window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(whole.clone())
                                            .build(window, cx)
                                    })
                                })
                                .child(label)
                        })
                        .child(
                            icon_button(("attach-x", i), IconName::X, "Remove").on_click(
                                cx.listener(move |this, _, _w, cx| {
                                    this.attachments.retain(|x| *x != name);
                                    cx.notify();
                                }),
                            ),
                        ),
                );
            }
            row
        });
        let paste_target = cx.entity().downgrade();
        let theme_drop = theme.primary;
        let composer = div()
            .id("composer")
            .drag_over::<DraggedPath>(move |d, _, _, _| d.border_color(theme_drop))
            .on_drop(
                cx.listener(|this, d: &DraggedPath, _w, cx| this.attach_from_tree(&d.path, cx)),
            )
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .corners_xl()
            .border_1()
            .border_color(theme.input)
            .bg(theme.secondary)
            .children(attach_chips)
            .child(
                Textarea::new(&self.chat_input)
                    .appearance(false)
                    .bordered(false)
                    .on_paste(move |item, _window, cx| {
                        paste_target
                            .update(cx, |this, cx| this.paste_into_chat(item, cx))
                            .unwrap_or(false)
                    }),
            )
            // What answers, then what to do: two lines that stay apart in a narrow panel.
            .child(picker)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(self.composer_tools(cx))
                    .child(used)
                    .children(self.context_meter(cx))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .child(self.microphone_button(cx))
                            .child(action),
                    ),
            );

        let bar = self.opinion_bar(cx).or_else(|| self.subagent_bar(cx));
        if let Some(bar) = bar {
            return self
                .panel_edge(div().size_full().flex().flex_col(), Panel::Chat)
                .border_color(theme.border)
                .child(header)
                .child(center)
                .child(bar);
        }

        let mut foot =
            div()
                .flex()
                .flex_col()
                .gap_2()
                .px_4()
                .pb_3()
                .when(self.agent_view.active, |d| {
                    let width = self.settings.text("chat_width");
                    d.w_full()
                        .when_some(super::agent_view::chat_width(&width), |d, w| d.max_w(w))
                        .mx_auto()
                });
        // The Agent view has a pane of its own for them.
        let changes_beside = self.agent_view.active && self.agent_view.changes;
        if let Some(t) = self.todo_bar(cx) {
            foot = foot.child(t);
        }
        if let Some(a) = self.approval_bar(cx) {
            foot = foot.child(a);
        }
        if !changes_beside {
            if let Some(p) = self.changes_panel(false, window, cx) {
                foot = foot.child(p);
            }
        }
        if let Some(n) = self.next_steps(window, cx) {
            foot = foot.child(n);
        }
        if let Some(r) = self.retry_bar(cx) {
            foot = foot.child(r);
        }
        if let Some(h) = self.usage_hint(now, cx) {
            foot = foot.child(h);
        }
        if let Some(p) = self.server_bar(cx).or_else(|| self.other_project_bar(cx)) {
            foot = foot.child(p);
        }
        if let Some(v) = self.voice_bar(cx) {
            foot = foot.child(v);
        }
        if let Some(c) = self.computer_bar(cx) {
            foot = foot.child(c);
        }
        if let Some(o) = self.options_bar(cx) {
            foot = foot.child(o);
        }
        if let Some(i) = self.idle_bar(now, cx) {
            foot = foot.child(i);
        }
        if let Some(u) = self.usage_card_view(now, cx) {
            foot = foot.child(u);
        }
        if let Some(q) = self.queue_bar(cx) {
            foot = foot.child(q);
        }
        if self.editing.is_some() || self.planning {
            let text = if self.planning {
                "Editing the plan. Sending switches this chat to Edit and carries it out."
            } else {
                "Editing a message. Sending replaces it and everything after it."
            };
            foot = foot.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().flex_1().child(text))
                    .child(
                        Button::new("edit-cancel")
                            .xsmall()
                            .ghost()
                            .label("Cancel")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.cancel_edit(window, cx)),
                            ),
                    ),
            );
        }
        let composer = self.with_composer_menu(composer, window, cx);
        foot = foot.child(composer);

        let panel = div().size_full().flex().flex_col();
        let panel = super::chat_find::takes_search_key(panel, cx);
        self.panel_edge(panel, Panel::Chat)
            .border_color(theme.border)
            .child(header)
            .child(center)
            .child(foot)
    }

    /// While a reply runs and a message is being written: what Enter does with it. The messages
    /// that wait are at the end of the log (`ChatLog::pending_row`).
    fn queue_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = self.current?;
        self.run_here()?;
        if self.chat_input.read(cx).value().trim().is_empty() {
            return None;
        }
        let waiting = self.run_here().is_some_and(|r| r.waiting);
        let hint = if self.run_outdated(current) && !waiting {
            "Enter queues a message for after this reply · Ctrl+Enter stops the reply and sends it in the new mode"
        } else if self.run_outdated(current) {
            "Enter sends it with your new settings and ends what runs in the background"
        } else if waiting {
            "Enter sends it now, what runs in the background goes on"
        } else {
            "Enter queues a message for after this reply · Ctrl+Enter sends it now"
        };
        let muted = cx.theme().muted_foreground;
        Some(
            div()
                .text_xs()
                .text_color(muted)
                .child(hint)
                .into_any_element(),
        )
    }

    /// Asks for the call the agent waits with right now.
    fn question_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let run = self.run_here()?;
        if let Some(bar) = self.choice_bar(run, cx) {
            return Some(bar);
        }
        let q = run.questions.first()?;
        if let Some(bar) = self.pane_question_bar(q, &run.panes, cx) {
            return Some(bar);
        }
        let theme = cx.theme().clone();
        let removal = q.call.is_removal();
        let first = self.settings.first_command_pending(run.account.id);
        let answer = |id: &'static str, label: &'static str, choice, cx: &mut Context<Self>| {
            Button::new(id)
                .xsmall()
                .label(label)
                .on_click(cx.listener(move |this, _, w, cx| this.answer_question(choice, w, cx)))
        };
        let mut lines = div().flex().flex_col().gap_0p5();
        if !q.call.detail.is_empty() {
            // Whole, or nearly: the user decides by it.
            let shown: String = q.call.detail.chars().take(800).collect();
            let more = if q.call.detail.chars().count() > 800 {
                "…"
            } else {
                ""
            };
            lines = lines.child(
                div()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.foreground)
                    .child(format!("{shown}{more}")),
            );
        }
        let note = |t: String| div().text_xs().text_color(theme.muted_foreground).child(t);
        if q.protected {
            lines = lines.child(note("Claude Code asks about this place every time.".into()));
        }
        if run.questions.len() > 1 {
            lines = lines.child(note(format!("{} more after this", run.questions.len() - 1)));
        }
        // In Ask and Plan only this one call is decided on.
        let reads = run.setup.mode.only_reads();
        let lasting = !removal && !q.protected && !reads;
        let server = self.on_server(self.current, run.account.provider);
        let first = first && server.is_none();
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap_1p5()
            .child(answer("ask-once", "Allow", Approval::Once, cx).primary())
            .when(
                lasting && self.can_allow_always(&q.call, server.as_deref()),
                |d| {
                    d.child(answer(
                        "ask-always",
                        super::chat::always_label(std::slice::from_ref(&q.call)),
                        Approval::Always,
                        cx,
                    ))
                },
            )
            .when(lasting, |d| {
                let (label, tip) = self.everything_label(first, server.as_deref());
                d.child(answer("ask-all", label, Approval::Everything, cx).tooltip(tip))
            })
            .child(answer("ask-no", "No", Approval::Deny, cx).danger());
        let color = if removal { theme.danger } else { theme.warning };
        let title =
            super::chat::question_title(&q.call, &run.account.name, first, server.as_deref());
        Some(
            banner(title, color)
                .flex()
                .flex_col()
                .gap_1p5()
                .child(lines)
                .child(buttons)
                .into_any_element(),
        )
    }

    /// The button that allows all of a kind, and what it does.
    pub(super) fn everything_label(
        &self,
        first: bool,
        server: Option<&str>,
    ) -> (&'static str, &'static str) {
        match server {
            Some(host) if self.is_root_on(host) => (
                "Allow everything for this reply",
                "Until this reply is done, run any command without asking.\nYou are root there, so it is not remembered. Deleting is still asked every time.",
            ),
            Some(_) => (
                "Allow everything on this server",
                "From now on, run any command on this server without asking.\nIt does not count for this PC or other servers. Deleting is still asked every time.",
            ),
            None if first => (
                "Allow commands for this account",
                "Do this and run any command without asking, from now on. Deleting is still asked every time.",
            ),
            None => (
                "Allow everything",
                "Do this and run any command without asking, from now on. Deleting is still asked every time.",
            ),
        }
    }

    /// Asks what to do with commands the agent was refused.
    pub(super) fn approval_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(bar) = self.question_bar(cx) {
            return Some(bar);
        }
        let p = self.approvals.get(&self.current?)?;
        let waiting = self.run_here().map(|r| r.waiting);
        // The agent works on something new: ask again once it is done.
        if waiting == Some(false) {
            return None;
        }
        let theme = cx.theme().clone();
        let mut lines = div().flex().flex_col().gap_0p5();
        for d in p.denials.iter().take(3) {
            let what = if d.detail.is_empty() {
                d.tool.clone()
            } else {
                d.detail.chars().take(160).collect()
            };
            let mark = if d.is_removal() { "Deletes: " } else { "" };
            lines = lines.child(
                div()
                    .text_xs()
                    .font_family("monospace")
                    .child(format!("{mark}{what}")),
            );
        }
        if p.denials.len() > 3 {
            lines = lines.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("and {} more", p.denials.len() - 3)),
            );
        }
        if waiting == Some(true) && !p.protected {
            lines = lines.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Allowing it ends what runs in the background."),
            );
        }
        let any_removal = p.denials.iter().any(|d| d.is_removal());
        let server = self.on_server(self.current, p.account.provider);
        let can_remember = p
            .denials
            .iter()
            .any(|d| !d.is_removal() && self.can_allow_always(d, server.as_deref()));
        // The agent went on without it (answers only count for next time), or allowing it does not help.
        let done = p.worked_around || p.protected;
        let mut buttons = div().flex().flex_wrap().gap_1p5();
        if !p.protected {
            buttons = buttons.child(
                Button::new("appr-once")
                    .when(!done, |b| b.primary())
                    .xsmall()
                    .label(if done {
                        "Allow after all"
                    } else {
                        "Allow once"
                    })
                    .on_click(
                        cx.listener(|this, _, w, cx| this.answer_approval(Approval::Once, w, cx)),
                    ),
            );
        }
        let reads = self.mode_of(self.current).only_reads();
        if can_remember && !p.protected && !reads {
            buttons = buttons.child(
                Button::new("appr-always")
                    .xsmall()
                    .label(if done {
                        "Allow from now on"
                    } else {
                        super::chat::always_label(&p.denials)
                    })
                    .on_click(
                        cx.listener(|this, _, w, cx| this.answer_approval(Approval::Always, w, cx)),
                    ),
            );
        }
        let only_removals = p.denials.iter().all(|d| d.is_removal());
        let first = server.is_none() && self.settings.first_command_pending(p.account.id);
        if !only_removals && !p.protected && !reads {
            let (label, tip) = self.everything_label(first, server.as_deref());
            buttons = buttons.child(
                Button::new("appr-all")
                    .xsmall()
                    .label(label)
                    .tooltip(tip)
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.answer_approval(Approval::Everything, w, cx)
                    })),
            );
        }
        buttons = buttons.child(
            Button::new("appr-deny")
                .when(!done, |b| b.danger())
                .xsmall()
                .label(if done { "Dismiss" } else { "Deny" })
                .on_click(
                    cx.listener(|this, _, w, cx| this.answer_approval(Approval::Deny, w, cx)),
                ),
        );
        let color = if done {
            theme.info
        } else if any_removal {
            theme.danger
        } else {
            theme.warning
        };
        Some(
            banner(super::chat::refused_title(p, first), color)
                .flex()
                .flex_col()
                .gap_1p5()
                .child(lines)
                .child(buttons)
                .into_any_element(),
        )
    }

    /// Offered when the last message has no reply: re-run it on another account.
    fn retry_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.run_here().is_some() || super::chat::unanswered(&self.messages).is_none() {
            return None;
        }
        let theme = cx.theme().clone();
        let mut bar = div().flex().flex_wrap().items_center().gap_1p5().child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("No reply yet. Retry on"),
        );
        let mut any = false;
        for r in self.accounts.iter().filter(|r| r.status == Status::Ready) {
            any = true;
            let id = r.account.id;
            bar = bar.child(chip(
                ("retry", id as usize),
                short_name(&r.account.name),
                false,
                &theme,
                cx.listener(move |this, _, window, cx| this.retry_on(id, window, cx)),
            ));
        }
        any.then(|| bar.into_any_element())
    }

    /// Warns when the selected account is close to a limit and points at a roomier one.
    fn usage_hint(&self, now: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let eff = self.selected.and_then(|id| self.status_label(id, now))?;
        let severity = eff.severity();
        if severity == Severity::Ok {
            return None;
        }
        let name = &self
            .accounts
            .iter()
            .find(|r| Some(r.account.id) == self.selected)?
            .account
            .name;
        let (kind, win) = eff.worst()?;
        let reset = win
            .resets_in
            .map(|s| format!(", resets in {}", usage::fmt_duration(s)))
            .unwrap_or_default();
        let msg = if severity == Severity::Critical {
            format!(
                "“{name}” is at its {kind} limit ({:.0}%{reset}).",
                win.fraction * 100.0
            )
        } else {
            format!(
                "“{name}” has used {:.0}% of its {kind} limit{reset}.",
                win.fraction * 100.0
            )
        };
        let color = if severity == Severity::Critical {
            theme.danger
        } else {
            theme.warning
        };
        // Message on its own line, button below: nothing has to fit side by side.
        let mut bar = banner(msg, color).flex().flex_col().items_start().gap_2();
        let best = self
            .accounts
            .iter()
            .filter(|r| r.status == Status::Ready && Some(r.account.id) != self.selected)
            .map(|r| {
                let peak = r
                    .usage
                    .as_ref()
                    .map(|u| usage::effective(u, now).peak())
                    .unwrap_or(0.0);
                (r, peak)
            })
            .filter(|(_, peak)| *peak < eff.peak())
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((r, _)) = best {
            let id = r.account.id;
            bar = bar.child(
                Button::new("switch-hint")
                    .small()
                    .outline()
                    .label(format!("Switch to “{}”", short_name(&r.account.name)))
                    .on_click(cx.listener(move |this, _, _w, cx| this.pick_account(id, cx))),
            );
        }
        Some(bar.into_any_element())
    }

    /// What the hover card of a changed file shows, read when the hover starts.
    pub(crate) fn change_preview(&self, i: usize) -> Option<super::change_preview::ChangePreview> {
        let c = self.shown_changes().get(i)?;
        let rel = self
            .workspace
            .as_deref()
            .and_then(|w| c.path.strip_prefix(w).ok())
            .unwrap_or(&c.path)
            .display()
            .to_string();
        use super::change_preview::{ChangeKind, ChangePreview};
        let deleted =
            |c: &super::ChangeRow| c.found.as_ref().is_some_and(|f| f.kind == Kind::Deleted);
        let kind = match (c.reverted, c.created) {
            (true, _) => ChangeKind::Reverted,
            (false, true) => ChangeKind::New,
            _ if deleted(c) => ChangeKind::Deleted,
            _ => ChangeKind::Edited,
        };
        Some(ChangePreview {
            rel,
            kind,
            note: c.found.as_ref().map(|f| f.label().0),
            hunks: c.hunks.len(),
            hunks_reverted: c.hunks.iter().filter(|(_, done)| *done).count(),
            diff: Some(c.diff.clone()),
            error: None,
            hint: "Click the name to show the diff here.",
        })
    }

    /// Folds or unfolds the "Agent changed N files" panel; the choice is kept across restarts.
    pub(crate) fn toggle_changes_folded(&mut self, cx: &mut Context<Self>) {
        self.changes_folded = !self.changes_folded;
        let v = if self.changes_folded { "on" } else { "off" };
        let _ = self.db.set_setting("changes_folded", v);
        cx.notify();
    }

    /// Files the agent changed in its latest turn, with diff and revert. `pane`: it fills a pane
    /// of its own (the Agent view) instead of sitting above the message box.
    pub(super) fn changes_panel(
        &self,
        pane: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let changes = self.shown_changes();
        if changes.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let folded = self.changes_folded && !pane;
        // With the room of a pane a handful of diffs are open from the start.
        let unfolded = pane && changes.len() <= PANE_DIFFS;
        let count = |sign: char| -> usize {
            changes
                .iter()
                .filter(|c| !c.reverted)
                .map(|c| c.diff.iter().filter(|l| l.starts_with(sign)).count())
                .sum()
        };
        let header = div()
            .id("changes-fold")
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .when(!pane, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(|this, _, _w, cx| this.toggle_changes_folded(cx)))
                    .child(
                        Icon::new(if folded {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .with_size(Size::XSmall),
                    )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Agent changed {} file(s)", changes.len())),
            )
            .children(self.proof_summary())
            // Folded: the totals stand in for the per-file rows.
            .when(folded || pane, |d| {
                d.child(
                    div()
                        .text_color(theme.success)
                        .child(format!("+{}", count('+'))),
                )
                .child(
                    div()
                        .text_color(theme.danger)
                        .child(format!("−{}", count('-'))),
                )
            });
        let mut col = div()
            .flex()
            .flex_col()
            .gap_1p5()
            .p_3()
            .when(!pane, |d| {
                d.corners_xl()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
            })
            .child(header);
        if folded {
            return Some(col.into_any_element());
        }
        for (i, c) in changes.iter().enumerate() {
            let added = c.diff.iter().filter(|l| l.starts_with('+')).count();
            let removed = c.diff.iter().filter(|l| l.starts_with('-')).count();
            let rel = self
                .workspace
                .as_deref()
                .and_then(|w| c.path.strip_prefix(w).ok())
                .unwrap_or(&c.path)
                .display()
                .to_string();
            let found = c.found.as_ref();
            let deleted = found.is_some_and(|f| f.kind == Kind::Deleted);
            let tag = match (c.reverted, c.created) {
                (true, _) => " (reverted)",
                (false, true) => " (new)",
                _ if deleted => " (deleted)",
                _ => "",
            };
            let show_diff = c.show_diff.unwrap_or(unfolded && !c.reverted);
            let path = c.path.clone();
            // The card reads the change when it opens, so nothing is copied per render.
            let me = cx.entity().downgrade();
            let preview = move |_: &mut Window, cx: &mut App| {
                let card = me.upgrade().and_then(|wb| wb.read(cx).change_preview(i));
                match card {
                    Some(card) => card.view(cx),
                    None => cx.new(|_| gpui_kit::Empty).into(),
                }
            };
            let mut line = div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(if show_diff {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .with_size(Size::XSmall)
                    .text_color(theme.muted_foreground),
                )
                .child(
                    div()
                        .id(("chg", i))
                        .tooltip(preview)
                        .tooltip_show_delay(std::time::Duration::from_millis(300))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _w, cx| {
                            let rows = this.current.and_then(|id| this.changes.get_mut(&id));
                            if let Some(c) = rows.and_then(|r| r.get_mut(i)) {
                                c.show_diff = Some(!show_diff);
                                cx.notify();
                            }
                        }))
                        .child(format!("{rel}{tag}")),
                )
                .children(found.filter(|_| !c.reverted).map(|f| {
                    let (word, tip) = f.label();
                    div()
                        .id(("chg-found", i))
                        .flex_none()
                        .text_xs()
                        .text_color(if f.unsure {
                            theme.warning
                        } else {
                            theme.muted_foreground
                        })
                        .child(word)
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                        })
                }))
                .children(self.proof_dot(i, &theme))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.success)
                        .child(format!("+{added}")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.danger)
                        .child(format!("−{removed}")),
                );
            if !c.reverted {
                line = line
                    .when(!deleted, |d| {
                        d.child(
                            Button::new(("open-chg", i))
                                .xsmall()
                                .ghost()
                                .label("Open")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_file(path.clone(), window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new(("rev-chg", i))
                            .xsmall()
                            .ghost()
                            .danger()
                            .label("Revert")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.revert_change(i, window, cx)
                            })),
                    );
            }
            col = col.child(line);
            if show_diff {
                let mut lines = div()
                    .id(("diff", i))
                    .max_h(px(if pane { 480. } else { 220. }))
                    .overflow_y_scroll()
                    .p_2()
                    .pr_4() // room for the scroll bar
                    .corners_md()
                    .bg(if pane {
                        theme.secondary
                    } else {
                        theme.background
                    })
                    .font_family(theme.mono_font_family.clone())
                    .text_xs();
                let line_color = |l: &str| match l.chars().next() {
                    Some('+') => theme.success,
                    Some('-') => theme.danger,
                    _ => theme.muted_foreground,
                };
                if c.hunks.len() > 1 && !c.reverted {
                    for (hi, (h, done)) in c.hunks.iter().enumerate() {
                        let head = div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt_1()
                            .text_color(theme.muted_foreground)
                            .child(format!("Change {} of {}", hi + 1, c.hunks.len()))
                            .child(div().flex_1())
                            .children(self.proof_mark(c, Some(h)).filter(|_| !done).and_then(|m| {
                                let (word, color, tip) = super::proof_view::mark_label(m, &theme)?;
                                let (color, tip) = match self.proof_doubt() {
                                    Some(why) => (theme.muted_foreground, format!("{why}\n{tip}")),
                                    None => (color, tip),
                                };
                                Some(
                                    div()
                                        .id(("proof-mark", i * 1000 + hi))
                                        .px_2()
                                        .text_color(color)
                                        .child(word)
                                        .tooltip(move |window, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(tip.clone())
                                                .build(window, cx)
                                        }),
                                )
                            }))
                            .child(if *done {
                                div().child("reverted").into_any_element()
                            } else {
                                Button::new(("rev-hunk", i * 1000 + hi))
                                    .xsmall()
                                    .ghost()
                                    .danger()
                                    .label("Revert this change")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.revert_hunk(i, hi, window, cx)
                                    }))
                                    .into_any_element()
                            });
                        lines = lines.child(head);
                        for l in h.lines.iter().take(120) {
                            let color = if *done {
                                theme.muted_foreground
                            } else {
                                line_color(l)
                            };
                            lines = lines.child(div().text_color(color).child(l.clone()));
                        }
                    }
                } else {
                    if let Some(note) = found.and_then(|f| f.note.clone()) {
                        lines = lines.child(div().text_color(theme.muted_foreground).child(note));
                    }
                    for l in c.diff.iter().take(400) {
                        lines = lines.child(div().text_color(line_color(l)).child(l.clone()));
                    }
                }
                col = col.child(super::own_scroll(
                    ("diff-wrap", i),
                    super::with_scrollbar(("diff-bar", i), lines, window, cx),
                ));
            }
        }
        let notes = self.current.and_then(|id| self.change_notes.get(&id));
        for note in notes.into_iter().flatten() {
            col = col.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(note.clone()),
            );
        }
        Some(col.children(self.proof_section(cx)).into_any_element())
    }
}

/// An account name short enough for a button or chip (long names end in "…").
fn short_name(name: &str) -> String {
    const MAX: usize = 22;
    if name.chars().count() <= MAX {
        name.to_string()
    } else {
        let cut: String = name.chars().take(MAX - 1).collect();
        format!("{}…", cut.trim_end())
    }
}

#[cfg(test)]
mod narrow_tests {
    use super::short_name;

    #[core::prelude::v1::test]
    fn long_account_names_are_shortened() {
        assert_eq!(short_name("Work"), "Work");
        let long = "My very long personal subscription name";
        let s = short_name(long);
        assert!(s.ends_with('…') && s.chars().count() <= 22, "{s}");
        assert_eq!(short_name("ééééééééééééééééééééééééé").chars().count(), 22);
    }
}
