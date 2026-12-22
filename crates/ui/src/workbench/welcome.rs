//! What the editor area shows when no file is open: quick actions, recent folders and the
//! main shortcuts.
use super::{
    CloneRepository, FindInFiles, NewChatAction, OpenFolder, QuickOpen, TogglePalette,
    ToggleTerminal, Workbench,
};
use crate::widgets::icon_button;
use gpui_kit::assets::IconName;
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;

/// Shortcuts listed on the welcome screen: (keymap id, label).
const SHORTCUTS: &[(&str, &str)] = &[
    ("palette", "All commands"),
    ("quick_open", "Go to file"),
    ("find_in_files", "Search in files"),
    ("toggle_terminal", "Terminal"),
    ("toggle_chat", "Chat panel"),
    ("open_folder", "Open folder"),
];

/// How many recent folders are listed.
const SHOWN: usize = 6;

impl Workbench {
    pub(crate) fn view_welcome(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let action = |id: &'static str, icon: IconName, label: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .text_sm()
                .text_color(theme.primary)
                .hover(|s| s.bg(theme.muted))
                .child(Icon::new(icon).with_size(Size::Small))
                .child(label)
        };
        let start = div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(section("Start", &theme))
            .child(
                action("w-open", IconName::FolderOpen, "Open folder…")
                    .on_click(|_, w, cx| w.dispatch_action(Box::new(OpenFolder), cx)),
            )
            .child(
                action("w-clone", IconName::CloudDownload, "Clone repository…")
                    .on_click(|_, w, cx| w.dispatch_action(Box::new(CloneRepository), cx)),
            )
            .child(
                action("w-chat", IconName::Sparkles, "New chat")
                    .on_click(|_, w, cx| w.dispatch_action(Box::new(NewChatAction), cx)),
            )
            .when(self.workspace.is_some(), |d| {
                d.child(
                    action("w-goto", IconName::Search, "Go to file…")
                        .on_click(|_, w, cx| w.dispatch_action(Box::new(QuickOpen), cx)),
                )
                .child(
                    action("w-find", IconName::Search, "Search in files")
                        .on_click(|_, w, cx| w.dispatch_action(Box::new(FindInFiles), cx)),
                )
                .child(
                    action("w-term", IconName::SquareTerminal, "Open terminal")
                        .on_click(|_, w, cx| w.dispatch_action(Box::new(ToggleTerminal), cx)),
                )
            })
            .child(
                action("w-palette", IconName::Menu, "All commands…")
                    .on_click(|_, w, cx| w.dispatch_action(Box::new(TogglePalette), cx)),
            );

        let recent = div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(section("Recent", &theme))
            .child(self.view_recent_list("w", SHOWN, cx));

        let mut keys = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("Shortcuts", &theme));
        for (id, label) in SHORTCUTS {
            let combo = self.keymap.get(id);
            if combo.is_empty() {
                continue;
            }
            keys = keys.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .px_2()
                    .text_sm()
                    .child(div().text_color(theme.muted_foreground).child(*label))
                    .child(
                        div()
                            .px_1p5()
                            .rounded_sm()
                            .bg(theme.muted)
                            .text_xs()
                            .font_family("monospace")
                            .child(crate::keymap::display(&combo)),
                    ),
            );
        }

        div()
            .id("welcome")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(760.))
                    .px_8()
                    .py_10()
                    .flex()
                    .flex_col()
                    .gap_8()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(crate::brand::APP_NAME),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child("Code with your AI accounts side by side."),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_10()
                            .child(div().w(px(260.)).child(start))
                            .child(div().flex_1().min_w(px(260.)).child(recent)),
                    )
                    .child(div().max_w(px(340.)).child(keys)),
            )
    }

    /// The recent folders as clickable rows (the open folder left out). `key` keeps element
    /// ids apart when the list is shown in two places.
    pub(crate) fn view_recent_list(
        &self,
        key: &'static str,
        limit: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let current = self
            .workspace
            .as_ref()
            .filter(|_| self.remote.is_none())
            .map(|w| w.to_string_lossy().into_owned());
        let mut recent = div().w_full().flex().flex_col().gap_0p5();
        let shown: Vec<(usize, String)> = self
            .recent
            .iter()
            .enumerate()
            .filter(|(_, p)| Some(*p) != current.as_ref())
            .take(limit)
            .map(|(i, p)| (i, p.clone()))
            .collect();
        if shown.is_empty() {
            recent = recent.child(
                div()
                    .px_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Folders you open show up here."),
            );
        }
        for (i, path) in shown {
            let (name, parent) = crate::recent::split_label(&path);
            let open = PathBuf::from(&path);
            let forget = path.clone();
            let row = SharedString::from(format!("{key}-recent-{i}"));
            recent = recent.child(
                div()
                    .id(row.clone())
                    .group(row.clone())
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.muted))
                    .child(
                        div()
                            .flex_none()
                            .text_sm()
                            .text_color(theme.primary)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(parent),
                    )
                    .child(
                        div()
                            .flex_none()
                            .invisible()
                            .group_hover(row, |s| s.visible())
                            .child(
                                icon_button(
                                    SharedString::from(format!("{key}-forget-{i}")),
                                    IconName::Close,
                                    "Remove from list",
                                )
                                .xsmall()
                                .on_click(cx.listener(
                                    move |this, _, _w, cx| {
                                        cx.stop_propagation();
                                        this.forget_recent(&forget, cx);
                                    },
                                )),
                            ),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        if ev.modifiers().secondary(cx) {
                            this.new_window(Some(&open), cx);
                            return;
                        }
                        this.open_recent(open.clone(), window, cx);
                    })),
            );
        }
        recent
    }

    /// Opens a folder from the recent list; drops it from the list if it is gone.
    pub(crate) fn open_recent(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let probe = dir.clone();
        let check = cx.background_spawn(async move { probe.is_dir() });
        cx.spawn_in(window, async move |this, cx| {
            let exists = check.await;
            this.update_in(cx, |this, window, cx| {
                if exists {
                    this.set_workspace(dir, window, cx);
                } else {
                    this.forget_recent(&dir.to_string_lossy(), cx);
                    this.editor_notice = format!("{} no longer exists.", dir.display());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn forget_recent(&mut self, path: &str, cx: &mut Context<Self>) {
        self.change_recent(|list| list.retain(|p| p != path));
        cx.notify();
    }

    pub(crate) fn read_recent(&self) -> Vec<String> {
        let saved = self.db.get_setting(crate::recent::SETTING).ok().flatten();
        saved.map_or_else(|| self.recent.clone(), |s| crate::recent::parse(&s))
    }

    /// Changes the list as it is saved now, since other windows add to it too.
    pub(crate) fn change_recent(&mut self, change: impl FnOnce(&mut Vec<String>)) {
        self.recent = self.read_recent();
        change(&mut self.recent);
        let _ = self.db.set_setting(
            crate::recent::SETTING,
            &crate::recent::to_setting(&self.recent),
        );
    }
}

fn section(title: &'static str, theme: &Theme) -> Div {
    div()
        .px_2()
        .pb_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.muted_foreground)
        .child(title.to_uppercase())
}
