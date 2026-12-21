use super::files::file_name;
use super::{Tab, Workbench};
use crate::widgets::{file_icon, icon_button};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Editor;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::Size;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

impl Workbench {
    pub(crate) fn view_editor(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        self.settle_tab_drags(cx);
        let me = cx.entity().downgrade();
        let tint = theme.primary.opacity(0.18);

        let mut tabs = div()
            .id("tabs")
            .flex()
            .flex_none()
            .items_end()
            .h(px(38.))
            .overflow_x_scroll()
            .bg(theme.tab_bar)
            .border_b_1()
            .border_color(theme.border);
        for (i, t) in self.tabs.iter().enumerate() {
            let active = i == self.active;
            let name = file_name(&t.path);
            let dirty = t.dirty;
            let preview = t.preview;
            let lifted = self.dragging_tab == Some(i);
            let menu_target = self.tab_target(i);
            let menu_me = me.clone();
            let me = me.clone();
            tabs = tabs.child(
                div()
                    .id(("tab", i))
                    .group("tab")
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h_full()
                    .pl_3()
                    .pr_1p5()
                    .border_r_1()
                    .border_color(theme.border)
                    .text_sm()
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(theme.tab_active)
                            .text_color(theme.tab_active_foreground)
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(2.))
                                    .bg(theme.primary),
                            )
                    })
                    .when(!active, |d| {
                        d.text_color(theme.muted_foreground)
                            .hover(|d| d.bg(theme.list_hover).text_color(theme.foreground))
                    })
                    // Drag a tab onto another one to put it in that slot.
                    .when(lifted, |d| d.opacity(0.45))
                    .on_drag(
                        super::tab_drag::DraggedTab {
                            from: i,
                            name: name.clone(),
                        },
                        move |d, grab, _, cx| {
                            me.update(cx, |this, cx| {
                                this.dragging_tab = Some(d.from);
                                cx.notify();
                            })
                            .ok();
                            cx.new(|_| super::tab_drag::TabGhost(d.name.clone(), grab))
                        },
                    )
                    .drag_over::<super::tab_drag::DraggedTab>(move |s, d, _, _| {
                        if d.from == i {
                            s
                        } else {
                            s.bg(tint)
                        }
                    })
                    .on_drop(
                        cx.listener(move |this, d: &super::tab_drag::DraggedTab, _w, cx| {
                            this.move_editor_tab(d.from, i, cx)
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        if ev.click_count() >= 2 {
                            if let Some(t) = this.tabs.get_mut(i) {
                                t.preview = false;
                            }
                        }
                        this.click_tab(i, window, cx)
                    }))
                    // Middle click closes, as in browsers and most editors.
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_tab(i, window, cx)
                        }),
                    )
                    .child(
                        Icon::new(file_icon(&name))
                            .with_size(Size::Small)
                            .text_color(if active {
                                theme.primary
                            } else {
                                theme.muted_foreground
                            }),
                    )
                    .child(div().when(preview, |d| d.italic()).child(name))
                    .child(
                        // A dirty tab shows a dot that turns into the close icon on hover.
                        div()
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(dirty, |d| {
                                d.child(
                                    div()
                                        .size(px(8.))
                                        .rounded_full()
                                        .bg(theme.warning)
                                        .group_hover("tab", |s| s.size(px(0.))),
                                )
                            })
                            .child(
                                div()
                                    .when(dirty, |d| d.absolute())
                                    .invisible()
                                    .group_hover("tab", |s| s.visible())
                                    .when(active, |d| d.visible())
                                    .child(
                                        icon_button(("close", i), IconName::X, "Close")
                                            .xsmall()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                // Not also a click on the tab: that would call
                                                // off "close again to discard".
                                                cx.stop_propagation();
                                                this.close_tab(i, window, cx)
                                            })),
                                    ),
                            ),
                    )
                    .context_menu(move |menu, _w, _cx| match &menu_target {
                        Some(t) => super::context_menu::build_tab_menu(menu, t, &menu_me),
                        None => menu,
                    }),
            );
        }

        // The empty space after the last tab: dropping there moves a tab to the end.
        tabs = tabs.child(
            div()
                .id("tabs-end")
                .flex_1()
                .min_w(px(40.))
                .h_full()
                .drag_over::<super::tab_drag::DraggedTab>(move |s, _, _, _| s.bg(tint))
                .on_drop(
                    cx.listener(|this, d: &super::tab_drag::DraggedTab, _w, cx| {
                        this.move_editor_tab(d.from, usize::MAX, cx)
                    }),
                ),
        );

        // Split and preview buttons at the end of the tab bar.
        let active_md = self
            .tabs
            .get(self.active)
            .is_some_and(|t| super::side_pane::is_markdown(&t.path));
        tabs = tabs.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_0p5()
                .h_full()
                .px_1()
                .when(active_md, |d| {
                    d.child(
                        icon_button(
                            "md-preview-btn",
                            IconName::Eye,
                            "Markdown preview (Ctrl+Shift+V)",
                        )
                        .xsmall()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_markdown_preview(window, cx)
                        })),
                    )
                })
                .child(
                    icon_button("split-btn", IconName::Columns2, "Split editor (Ctrl+\\)")
                        .xsmall()
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_split(window, cx))),
                ),
        );

        let code_size = px(self.settings.int("editor_font_size") as f32);
        let side = self.view_side_pane(code_size, cx);
        let body: AnyElement = match self.tabs.get(self.active) {
            Some(tab) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .relative()
                        .child(tab_body(tab, code_size, cx))
                        .child(zoom_wheel_catcher(cx.entity().downgrade())),
                )
                .children(side)
                .into_any_element(),
            None => self.view_welcome(cx).into_any_element(),
        };

        let mut col = div().size_full().flex().flex_col();
        if !self.tabs.is_empty() {
            col = col.child(tabs);
        }
        col.child(body)
    }
}

/// What a tab shows: its editor, or the picture of an image file.
pub(crate) fn tab_body(tab: &Tab, code_size: Pixels, cx: &App) -> AnyElement {
    match &tab.image {
        Some(f) => super::image_tab::view(f, cx),
        None => Editor::new(&tab.editor)
            .h(relative(1.))
            .bordered(false)
            .text_size(code_size)
            .into_any_element(),
    }
}

/// Pixels of touchpad scrolling per zoom step (a mouse wheel notch is one step).
const ZOOM_PIXELS_PER_STEP: f32 = 40.;

/// Ctrl+wheel over the code zooms it. The editor scrolls on the same event and gpui has no
/// capture-phase scroll listener on elements, so this paints one itself: in the capture
/// phase it runs before the editor and stops the event. Plain wheel events pass through.
fn zoom_wheel_catcher(wb: WeakEntity<Workbench>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let wb = wb.clone();
            window.on_mouse_event(move |ev: &ScrollEvent, phase, _window, cx| {
                if phase != DispatchPhase::Capture
                    || !ev.modifiers.secondary(cx)
                    || !bounds.contains(&ev.position)
                {
                    return;
                }
                cx.stop_propagation();
                let lines = match ev.delta {
                    ScrollDelta::Lines(d) => d.y,
                    ScrollDelta::Pixels(d) => f32::from(d.y) / ZOOM_PIXELS_PER_STEP,
                };
                wb.update(cx, |wb, cx| wb.zoom_wheel_by(lines, cx)).ok();
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Workbench {
    /// Ctrl+wheel: wheel up (positive) zooms in. Small touchpad amounts add up to a step.
    fn zoom_wheel_by(&mut self, lines: f32, cx: &mut Context<Self>) {
        self.zoom_wheel += lines;
        let steps = self.zoom_wheel.trunc();
        if steps != 0. {
            self.zoom_wheel -= steps;
            self.zoom_editor(steps as i64, cx);
        }
    }

    /// Changes the code font size by `steps` points; `0` resets it to the default.
    pub(crate) fn zoom_editor(&mut self, steps: i64, cx: &mut Context<Self>) {
        const KEY: &str = "editor_font_size";
        if steps == 0 {
            self.settings.reset(&self.db, KEY);
        } else {
            // `set` clamps to the setting's range (8 to 32).
            let next = self.settings.int(KEY) + steps;
            self.settings.set(&self.db, KEY, &next.to_string());
        }
        cx.notify();
    }
}
