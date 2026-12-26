//! The Agent view: the window arranged around the chat instead of the editor. The side bar (the
//! chats, or files, search, Source Control) is on the left, the open chat is large in the middle (the terminal can sit under it), and the files
//! it changed are on the right. It shows the same chats as the editor's chat panel; only the
//! arrangement is its own. What it remembers is `crate::agent_view`.
use super::restore::{sidebar_mode, sidebar_name};
use super::{Screen, SidebarMode, Workbench};
use crate::agent_view::SETTING;
use crate::layout::Panel;
use crate::widgets::{empty_state, icon_button, section_label};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable, ResizableState};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Widest the messages and the message box get, so lines stay readable in a big window.
pub(super) const CHAT_WIDTH: f32 = 860.;

impl Workbench {
    pub(crate) fn toggle_agent_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.agent_view.active {
            self.leave_agent_view(cx);
        } else {
            self.enter_agent_view(window, cx);
        }
        self.screen = Screen::Workbench;
    }

    /// Shows the Agent view as it was left. The editor's own layout is not touched.
    pub(crate) fn enter_agent_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.agent_view.active {
            return;
        }
        self.agent_view.active = true;
        self.editor_terminal = std::mem::replace(&mut self.show_terminal, false);
        let mode = sidebar_mode(&self.agent_view.sidebar);
        self.editor_sidebar = std::mem::replace(&mut self.sidebar, mode);
        self.refresh_shown_git(window, cx);
        if self.agent_view.terminal {
            self.toggle_terminal(window, cx);
        }
        // Never leave the keyboard in a file that is no longer on screen.
        self.chat_input.update(cx, |s, cx| s.focus(window, cx));
        self.save_agent_view(false, cx);
        cx.notify();
    }

    /// The Source Control panel came on screen with the view: bring it up to date.
    fn refresh_shown_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.agent_view.list && self.sidebar == SidebarMode::Git {
            self.poll_git(window, cx);
            self.refresh_scm_extras(cx);
        }
    }

    /// Back to the editor, with the panels it had. Does nothing when it is already shown. Only
    /// opening a file (or the user) does this; everything else works in the Agent view too.
    pub(crate) fn leave_agent_view(&mut self, cx: &mut Context<Self>) {
        if !self.agent_view.active {
            return;
        }
        self.keep_agent_widths(cx);
        self.agent_view.active = false;
        self.agent_view.terminal = std::mem::replace(&mut self.show_terminal, self.editor_terminal);
        self.agent_view.sidebar = sidebar_name(self.sidebar).into();
        self.sidebar = self.editor_sidebar;
        self.save_agent_view(false, cx);
        cx.notify();
    }

    fn keep_agent_widths(&mut self, cx: &App) {
        let sizes = self.agent_layout.read(cx).sizes();
        let sizes: Vec<f32> = sizes.iter().map(|w| f32::from(*w)).collect();
        self.agent_view.take_widths(&sizes);
    }

    /// Stores what the view remembers, if it changed. `closing`: store it anyway, so the next
    /// start follows the window that was closed last.
    pub(crate) fn save_agent_view(&mut self, closing: bool, cx: &App) {
        if self.agent_view.active {
            self.keep_agent_widths(cx);
            self.agent_view.terminal = self.show_terminal && self.terminal.is_some();
            self.agent_view.sidebar = sidebar_name(self.sidebar).into();
        }
        let json = self.agent_view.to_json();
        if closing || json != self.agent_view_saved {
            let _ = self.db.set_setting(SETTING, &json);
            self.agent_view_saved = json;
        }
    }

    pub(crate) fn show_agent_list(&mut self, show: bool, cx: &mut Context<Self>) {
        self.keep_agent_widths(cx);
        self.agent_view.list = show;
        self.agent_layout = cx.new(|_| ResizableState::default());
        cx.notify();
    }

    pub(crate) fn toggle_agent_changes(&mut self, cx: &mut Context<Self>) {
        self.keep_agent_widths(cx);
        self.agent_view.changes = !self.agent_view.changes;
        self.agent_layout = cx.new(|_| ResizableState::default());
        cx.notify();
    }

    /// The border between a panel and what is next to it, wherever the panel is now.
    pub(super) fn panel_edge(&self, d: Div, panel: Panel) -> Div {
        if !self.agent_view.active {
            return super::docking::edge_border(d, self.panel_layout().dock_of(panel));
        }
        match panel {
            Panel::Sidebar => d.border_r_1(),
            Panel::Chat => d,
            Panel::Terminal => d.border_t_1(),
        }
    }

    pub(crate) fn view_agent(
        &mut self,
        terminal_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (list, changes) = (self.agent_view.list, self.agent_view.changes);
        let (list_w, changes_w) = (self.agent_view.list_width, self.agent_view.changes_width);
        let list = list.then(|| self.view_sidebar(window, cx).into_any_element());
        let changes = changes.then(|| self.agent_changes(window, cx));
        let chat = self.view_chat(window, cx).into_any_element();
        let center = if terminal_open {
            let terminal = self.view_terminal(window, cx);
            v_resizable("agent-center")
                .with_state(&self.agent_term_layout)
                .child(
                    resizable_panel()
                        .size_range(px(200.)..px(4000.))
                        .child(chat),
                )
                .child(
                    resizable_panel()
                        .size(px(280.))
                        .size_range(px(100.)..px(1400.))
                        .child(terminal),
                )
                .into_any_element()
        } else {
            chat
        };
        let mut panes = h_resizable("agent-panes").with_state(&self.agent_layout);
        if let Some(list) = list {
            panes = panes.child(
                resizable_panel()
                    .size(px(list_w))
                    .size_range(px(180.)..px(4000.))
                    .child(list),
            );
        }
        panes = panes.child(
            resizable_panel()
                .size_range(px(340.)..px(4000.))
                .child(center),
        );
        if let Some(changes) = changes {
            panes = panes.child(
                resizable_panel()
                    .size(px(changes_w))
                    .size_range(px(240.)..px(4000.))
                    .child(changes),
            );
        }
        div()
            .id("agent-view")
            .size_full()
            .child(panes)
            .into_any_element()
    }

    /// The files the open chat changed, with their diffs.
    fn agent_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(40.))
            .pl_4()
            .pr_2()
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_1().child(section_label("Changes", &theme)))
            .child(
                icon_button(
                    "agent-changes-close",
                    IconName::PanelRightClose,
                    "Hide the changes",
                )
                .on_click(cx.listener(|this, _, _w, cx| this.toggle_agent_changes(cx))),
            );
        let body = match self.changes_panel(true, window, cx) {
            Some(panel) => super::with_scrollbar(
                "agent-changes-bar",
                div()
                    .id("agent-changes")
                    .size_full()
                    .overflow_y_scroll()
                    .child(panel),
                window,
                cx,
            )
            .size_full()
            .into_any_element(),
            None => {
                let hint = if self.run_here().is_some() {
                    "Files show up here as soon as the agent changes them."
                } else {
                    "The files the agent changes in its latest reply show up here."
                };
                empty_state(IconName::Files, "No changes yet", hint, &theme)
                    .when(self.git.is_some(), |d| {
                        d.child(
                            Button::new("agent-open-git")
                                .small()
                                .icon(Icon::new(IconName::GitBranch))
                                .label("Open Source Control")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show_source_control(window, cx)
                                })),
                        )
                    })
                    .into_any_element()
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme.border)
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// The "Editor | Agent" switch in the title bar.
    pub(super) fn view_switch(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let part = |id: &'static str, label: &'static str, tip: &'static str, on: bool| {
            div()
                .id(id)
                .px_2p5()
                .h_full()
                .flex()
                .items_center()
                .rounded_sm()
                .cursor_pointer()
                .when(on, |d| {
                    d.bg(theme.background)
                        .text_color(theme.foreground)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!on, |d| d.hover(|d| d.text_color(theme.foreground)))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                })
                // A press here is a click, never the start of a window drag.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .child(label)
        };
        let agent = self.agent_view.active;
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(24.))
            .p_0p5()
            .rounded_md()
            .bg(theme.muted)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                part("view-editor", "Editor", "Files and code first", !agent).on_click(
                    cx.listener(|this, _, _w, cx| {
                        this.leave_agent_view(cx);
                        this.screen = Screen::Workbench;
                        cx.notify();
                    }),
                ),
            )
            .child(
                part(
                    "view-agent",
                    "Agent",
                    "Chats and their changes first",
                    agent,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.enter_agent_view(window, cx);
                    this.screen = Screen::Workbench;
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    /// Makes sure the side bar can be seen in the Agent view. True when that is on screen; the
    /// editor's own side bar is then left alone.
    pub(super) fn reveal_agent_sidebar(&mut self, cx: &mut Context<Self>) -> bool {
        if self.agent_view.active && !self.agent_view.list {
            self.show_agent_list(true, cx);
        }
        self.agent_view.active
    }

    /// Another folder was opened: the editor starts with its files, the Agent view stays as it is.
    pub(super) fn sidebar_to_files(&mut self) {
        if self.agent_view.active {
            self.editor_sidebar = SidebarMode::Files;
        } else {
            self.sidebar = SidebarMode::Files;
        }
    }
}
