use super::chat::Approval;
use super::fs_ops::DraggedPath;
use super::{Status, Workbench};
use crate::layout::Panel;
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
                "Add an account from the rail on the left to begin."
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
        let ready: Vec<(i64, String)> = self
            .accounts
            .iter()
            .filter(|r| r.status == Status::Ready)
            .map(|r| (r.account.id, r.account.name.clone()))
            .collect();
        let any_ready = !ready.is_empty();
        if any_ready {
            let current = ready
                .iter()
                .find(|(id, _)| Some(*id) == self.selected)
                .map_or_else(|| "Choose an account".to_string(), |(_, n)| short_name(n));
            let me = cx.entity().downgrade();
            picker = picker.child(
                Button::new("account-picker")
                    .small()
                    .ghost()
                    .icon(Icon::new(IconName::User))
                    .label(current)
                    .dropdown_caret(true)
                    .tooltip("Account used for this chat (each chat has its own)")
                    .dropdown_menu(move |mut menu, _w, _cx| {
                        for (id, name) in &ready {
                            let (me, id) = (me.clone(), *id);
                            menu = menu.item(
                                PopupMenuItem::new(name.clone())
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
            for (i, part) in eff.short_label().split(" · ").enumerate() {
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
                if agents::images::is_image(&path) {
                    let label = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| a.clone());
                    row = row.child(
                        div()
                            .id(("attach-img", i))
                            .relative()
                            .size(px(56.))
                            .rounded_md()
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
                        .child(div().max_w(px(220.)).truncate().child(a.clone()))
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
        let active_file = self.tabs.get(self.active).map(|t| t.path.clone());
        let paste_target = cx.entity().downgrade();
        let theme_drop = theme.primary;
        let composer = div()
            .id("composer")
            .drag_over::<DraggedPath>(move |d, _, _, _| d.border_color(theme_drop))
            .on_drop(cx.listener(|this, d: &DraggedPath, _w, cx| this.attach_path(&d.path, cx)))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_xl()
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
                    .child(
                        icon_button("attach-file", IconName::Paperclip, "Attach the open file")
                            .flex_none()
                            .disabled(active_file.is_none())
                            .on_click(cx.listener(move |this, _, _w, cx| {
                                if let Some(p) = &active_file {
                                    this.attach_path(p, cx);
                                }
                            })),
                    )
                    .child(
                        icon_button(
                            "attempt-from-chat",
                            IconName::Columns2,
                            "Try this on several accounts at once, each in its own copy",
                        )
                        .flex_none()
                        .disabled(self.workspace.is_none() || self.remote.is_some())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.new_attempt_form(window, cx)),
                        ),
                    )
                    .children(self.computer_button(cx))
                    .child(used)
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

        if let Some(bar) = self.subagent_bar(cx) {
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
                    d.w_full()
                        .max_w(px(super::agent_view::CHAT_WIDTH))
                        .mx_auto()
                });
        // The Agent view has a pane of its own for them.
        let changes_beside = self.agent_view.active && self.agent_view.changes;
        if let Some(a) = self.approval_bar(cx) {
            foot = foot.child(a);
        }
        if !changes_beside {
            if let Some(p) = self.changes_panel(false, window, cx) {
                foot = foot.child(p);
            }
        }
        if let Some(r) = self.retry_bar(cx) {
            foot = foot.child(r);
        }
        if let Some(h) = self.usage_hint(now, cx) {
            foot = foot.child(h);
        }
        if let Some(p) = self.other_project_bar(cx) {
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
        if let Some(sug) = self.skill_suggestions(cx) {
            foot = foot.child(sug);
        }
        if let Some(m) = self.mention_chips(window, cx) {
            foot = foot.child(m);
        }
        if let Some(q) = self.queue_bar(cx) {
            foot = foot.child(q);
        }
        if self.editing.is_some() {
            foot =
                foot.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().flex_1().child(
                            "Editing a message. Sending replaces it and everything after it.",
                        ))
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
        foot = foot.child(composer);

        self.panel_edge(div().size_full().flex().flex_col(), Panel::Chat)
            .border_color(theme.border)
            .child(header)
            .child(center)
            .child(foot)
    }

    /// Messages written during a reply: sent into it and not read yet, then the queue.
    fn queue_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = self.current?;
        let steered: Vec<&super::Queued> = self
            .run_here()
            .iter()
            .flat_map(|r| r.steered.iter())
            .collect();
        let queued: Vec<(usize, &super::Queued)> = self
            .queued
            .iter()
            .enumerate()
            .filter(|(_, q)| q.chat_id == current)
            .collect();
        let busy = self.run_here().is_some();
        let typing = busy && !self.chat_input.read(cx).value().trim().is_empty();
        if steered.is_empty() && queued.is_empty() && !typing {
            return None;
        }
        let theme = cx.theme().clone();
        let line = |text: &str| {
            let first = text.lines().next().unwrap_or("").to_string();
            div().flex_1().min_w_0().truncate().child(first)
        };
        let mut list = div().flex().flex_col().gap_1().text_xs();
        for q in steered {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(theme.muted_foreground)
                    .child(Icon::new(IconName::LoaderCircle).with_size(Size::XSmall))
                    .child(line(&q.text))
                    .child(div().flex_none().child("waiting for the agent to read it")),
            );
        }
        for (i, q) in queued {
            let now_tip = if busy { "Send now" } else { "Send" };
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child("Queued"),
                    )
                    .child(line(&q.text))
                    .child(
                        icon_button(("queued-send", i), IconName::ArrowUp, now_tip).on_click(
                            cx.listener(move |this, _, window, cx| {
                                if i < this.queued.len() {
                                    let q = this.queued.remove(i);
                                    this.steer(q, window, cx);
                                    cx.notify();
                                }
                            }),
                        ),
                    )
                    .child(
                        icon_button(("queued-edit", i), IconName::Pencil, "Edit").on_click(
                            cx.listener(move |this, _, window, cx| this.edit_queued(i, window, cx)),
                        ),
                    )
                    .child(
                        icon_button(("queued-x", i), IconName::X, "Remove").on_click(cx.listener(
                            move |this, _, _w, cx| {
                                if i < this.queued.len() {
                                    this.queued.remove(i);
                                }
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        if busy {
            let hint = if self.run_outdated(current) {
                "Enter sends it with your new settings and ends what runs in the background"
            } else if self.run_here().is_some_and(|r| r.waiting) {
                "Enter sends it now, what runs in the background goes on"
            } else {
                "Enter queues a message for after this reply · Ctrl+Enter sends it now"
            };
            list = list.child(div().text_color(theme.muted_foreground).child(hint));
        }
        Some(list.into_any_element())
    }

    /// Asks for the call the agent waits with right now.
    fn question_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let run = self.run_here()?;
        let q = run.questions.first()?;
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
        let lasting = !removal && !q.protected;
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap_1p5()
            .child(answer("ask-once", "Allow", Approval::Once, cx).primary())
            .when(lasting && !q.call.lasting_rules().is_empty(), |d| {
                d.child(answer(
                    "ask-always",
                    "Always allow this",
                    Approval::Always,
                    cx,
                ))
            })
            .when(lasting, |d| {
                let label = if first {
                    "Allow commands for this account"
                } else {
                    "Allow everything"
                };
                d.child(
                    answer("ask-all", label, Approval::Everything, cx)
                        .tooltip("Do this and run any command without asking, from now on. Deleting is still asked every time."),
                )
            })
            .child(answer("ask-no", "No", Approval::Deny, cx).danger());
        let color = if removal { theme.danger } else { theme.warning };
        let title = super::chat::question_title(&q.call, &run.account.name, first);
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

    /// Asks what to do with commands the agent was refused.
    fn approval_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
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
        let can_remember = p
            .denials
            .iter()
            .any(|d| !d.is_removal() && !d.lasting_rules().is_empty());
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
        if can_remember && !p.protected {
            buttons = buttons.child(
                Button::new("appr-always")
                    .xsmall()
                    .label(if done {
                        "Allow from now on"
                    } else {
                        "Always allow this"
                    })
                    .on_click(
                        cx.listener(|this, _, w, cx| this.answer_approval(Approval::Always, w, cx)),
                    ),
            );
        }
        let only_removals = p.denials.iter().all(|d| d.is_removal());
        let first = self.settings.first_command_pending(p.account.id);
        if !only_removals && !p.protected {
            buttons = buttons.child(
                Button::new("appr-all")
                    .xsmall()
                    .label(if first {
                        "Allow commands for this account"
                    } else {
                        "Allow everything"
                    })
                    .tooltip("Do this and run any command without asking, from now on. Deleting is still asked every time.")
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
        let kind = match (c.reverted, c.created) {
            (true, _) => ChangeKind::Reverted,
            (false, true) => ChangeKind::New,
            _ => ChangeKind::Edited,
        };
        Some(ChangePreview {
            rel,
            kind,
            note: None,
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
                d.rounded_xl()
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
            let tag = match (c.reverted, c.created) {
                (true, _) => " (reverted)",
                (false, true) => " (new)",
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
                    .child(
                        Button::new(("open-chg", i))
                            .xsmall()
                            .ghost()
                            .label("Open")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_file(path.clone(), window, cx)
                            })),
                    )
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
                    .rounded_md()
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
        Some(col.children(self.proof_section(cx)).into_any_element())
    }
}

/// One compact chip for a tool call. `state` is `Some(None)` while it runs.
pub(super) fn tool_line(summary: &str, state: Option<Option<bool>>, theme: &Theme) -> AnyElement {
    let (icon, color) = match state {
        Some(None) => (IconName::LoaderCircle, theme.muted_foreground),
        Some(Some(false)) => (IconName::X, theme.danger),
        _ => (IconName::Check, theme.success),
    };
    div()
        .flex()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .max_w_full()
                .px_2p5()
                .py_1()
                .rounded_md()
                .bg(theme.muted)
                .text_xs()
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.muted_foreground)
                .child(Icon::new(icon).with_size(Size::XSmall).text_color(color))
                .child(div().min_w_0().truncate().child(summary.to_string())),
        )
        .into_any_element()
}

impl Workbench {
    /// Files matching the `@word` being typed; clicking one attaches it.
    fn mention_chips(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (start, end, files) = self.mention_matches(window, cx)?;
        let theme = cx.theme().clone();
        let root = self.workspace.clone().unwrap_or_default();
        let mut row = div().flex().flex_wrap().items_center().gap_1p5().child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Attach:"),
        );
        for (i, p) in files.into_iter().enumerate() {
            let label = p.strip_prefix(&root).unwrap_or(&p).display().to_string();
            row = row.child(chip(
                ("mention", i),
                label,
                false,
                &theme,
                cx.listener(move |this, _, window, cx| {
                    this.pick_mention(start, end, p.clone(), window, cx)
                }),
            ));
        }
        Some(row.into_any_element())
    }

    /// `/skill` suggestions shown while the message starts with a slash.
    fn skill_suggestions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let typed = self.chat_input.read(cx).value();
        let prefix = typed.strip_prefix('/')?;
        if prefix.contains(char::is_whitespace) {
            return None;
        }
        let theme = cx.theme().clone();
        let matches: Vec<&skills::Skill> = match self.selected {
            Some(account) => self
                .library
                .iter()
                .filter(|s| s.name.starts_with(prefix) && self.skill_enabled(account, &s.name))
                .take(8)
                .collect(),
            None => Vec::new(),
        };
        let lower = prefix.to_ascii_lowercase();
        let clear = "clear".starts_with(&lower);
        let usage = "usage".starts_with(&lower);
        if matches.is_empty() && !clear && !usage {
            return None;
        }
        let mut row = div().flex().flex_wrap().items_center().gap_1p5();
        if clear {
            row = row.child(chip(
                "slash-clear",
                "/clear  new chat",
                false,
                &theme,
                cx.listener(|this, _, window, cx| {
                    this.chat_input
                        .update(cx, |st, cx| st.set_value("/clear", window, cx));
                    this.send(window, cx);
                }),
            ));
        }
        if usage {
            row = row.child(chip(
                "slash-usage",
                "/usage  limits",
                false,
                &theme,
                cx.listener(|this, _, window, cx| {
                    this.chat_input
                        .update(cx, |st, cx| st.set_value("/usage", window, cx));
                    this.send(window, cx);
                }),
            ));
        }
        if !matches.is_empty() {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Skills:"),
            );
        }
        for (i, s) in matches.into_iter().enumerate() {
            let name = s.name.clone();
            row = row.child(chip(
                ("slash", i),
                format!("/{}", s.name),
                false,
                &theme,
                cx.listener(move |this, _, window, cx| {
                    let text = format!("/{name} ");
                    this.chat_input.update(cx, |st, cx| {
                        st.set_value(text.clone(), window, cx);
                        st.focus(window, cx);
                    });
                    cx.notify();
                }),
            ));
        }
        Some(row.into_any_element())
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
