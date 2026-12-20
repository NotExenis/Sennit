//! The pane to the right of the editor: a second open file (split editor) or a live preview
//! of a Markdown file. One editor state can only be shown once, so the split shows another
//! open tab, never the same one twice.
use super::files::file_name;
use super::Workbench;
use crate::widgets::icon_button;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Editor;
use gpui_kit::component::text::TextView;
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::*;
use std::path::PathBuf;

#[derive(Clone, PartialEq)]
pub enum SidePane {
    /// Another open tab, by path.
    Tab(PathBuf),
    /// A rendered preview of this Markdown tab.
    Preview(PathBuf),
}

pub(crate) fn is_markdown(path: &std::path::Path) -> bool {
    crate::workspace::language_name(path) == "markdown"
}

impl Workbench {
    /// Index of the tab shown in the split, if any.
    pub(crate) fn side_tab(&self) -> Option<usize> {
        match &self.side_pane {
            Some(SidePane::Tab(p)) => self.tabs.iter().position(|t| &t.path == p),
            _ => None,
        }
    }

    /// Drops a side pane whose tab was closed, or whose file became the active one.
    pub(crate) fn settle_side_pane(&mut self) {
        let active = self.tabs.get(self.active).map(|t| t.path.clone());
        let keep = match &self.side_pane {
            None => return,
            Some(SidePane::Tab(p)) => {
                Some(p) != active.as_ref() && self.tabs.iter().any(|t| &t.path == p)
            }
            Some(SidePane::Preview(p)) => self.tabs.iter().any(|t| &t.path == p),
        };
        if !keep {
            self.side_pane = None;
        }
    }

    /// Ctrl+\: shows the active file on the right and the previous tab on the left, or
    /// closes the split.
    pub(crate) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.side_pane, Some(SidePane::Tab(_))) {
            self.side_pane = None;
            cx.notify();
            return;
        }
        if self.tabs.len() < 2 {
            self.info_notice = "Open a second file to show two side by side.".into();
            cx.notify();
            return;
        }
        let right = self.active.min(self.tabs.len() - 1);
        self.side_pane = Some(SidePane::Tab(self.tabs[right].path.clone()));
        self.active = if right > 0 { right - 1 } else { 1 };
        let editor = self.tabs[right].editor.clone();
        editor.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Ctrl+Shift+V: a live preview of the Markdown file in the active tab, or closes it.
    pub(crate) fn toggle_markdown_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.side_pane, Some(SidePane::Preview(_))) {
            self.side_pane = None;
            cx.notify();
            return;
        }
        let Some(i) = self.focused_tab(window, cx) else {
            return;
        };
        let path = self.tabs[i].path.clone();
        if !is_markdown(&path) {
            self.info_notice = "The preview is for Markdown (.md) files.".into();
            cx.notify();
            return;
        }
        // The previewed file goes on the left so it can be edited next to its preview.
        self.active = i;
        self.side_pane = Some(SidePane::Preview(path));
        cx.notify();
    }

    /// A tab click: the file shown in the split gets the focus there instead of also
    /// opening on the left.
    pub(crate) fn click_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.side_tab() == Some(i) {
            let editor = self.tabs[i].editor.clone();
            editor.update(cx, |s, cx| s.focus(window, cx));
            return;
        }
        self.activate_tab(i, cx);
    }

    pub(crate) fn view_side_pane(
        &mut self,
        code_size: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.settle_side_pane();
        let theme = cx.theme().clone();
        let (path, body): (PathBuf, AnyElement) = match self.side_pane.clone()? {
            SidePane::Tab(p) => {
                let tab = self.tabs.iter().find(|t| t.path == p)?;
                (
                    p,
                    Editor::new(&tab.editor)
                        .h(relative(1.))
                        .bordered(false)
                        .text_size(code_size)
                        .into_any_element(),
                )
            }
            SidePane::Preview(p) => {
                let tab = self.tabs.iter().find(|t| t.path == p)?;
                let text = tab.editor.read(cx).value();
                (
                    p,
                    div()
                        .id("md-preview")
                        .size_full()
                        .overflow_y_scroll()
                        .px_6()
                        .py_4()
                        .child(TextView::markdown("md-preview-text", text).selectable(true))
                        .into_any_element(),
                )
            }
        };
        let preview = matches!(self.side_pane, Some(SidePane::Preview(_)));
        let title = if preview {
            format!("Preview: {}", file_name(&path))
        } else {
            file_name(&path).to_string()
        };
        Some(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .h(px(30.))
                        .pl_3()
                        .pr_1()
                        .bg(theme.tab_bar)
                        .border_b_1()
                        .border_color(theme.border)
                        .text_sm()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(
                                    Icon::new(if preview {
                                        IconName::Eye
                                    } else {
                                        IconName::Columns2
                                    })
                                    .with_size(Size::Small)
                                    .text_color(theme.muted_foreground),
                                )
                                .child(div().truncate().child(title)),
                        )
                        .child(
                            icon_button("side-close", IconName::X, "Close")
                                .xsmall()
                                .on_click(cx.listener(|this, _, _w, cx| {
                                    this.side_pane = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(div().flex_1().min_h_0().relative().child(body))
                .into_any_element(),
        )
    }
}
