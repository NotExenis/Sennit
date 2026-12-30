//! Where the pane is: a column to the right of the editor or the Agent view, or on top of them
//! when the window is too narrow for both.
use super::super::{Screen, Workbench};
use crate::widgets::{banner, empty_state, icon_button};
use ::panes::ToProgram;
use gpui_kit::assets::IconName;
use gpui_kit::component::resizable::{
    h_resizable, resizable_panel, ResizablePanelEvent, ResizableState,
};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Where the width is stored.
const WIDTH_KEY: &str = "pane_width";
const WIDTH: f32 = 420.;
const MIN_WIDTH: f32 = 280.;
/// What the main view keeps at least.
const MIN_MAIN: f32 = 400.;
/// The icons on the left of the window, which are not part of the main view.
const RAIL: f32 = 56.;
/// In windows narrower than this, the pane does not fit beside the main view.
const NARROW: f32 = 1000.;

/// How the pane is laid out.
pub(super) struct Area {
    layout: Entity<ResizableState>,
    /// The saved width, once it was read.
    width: Option<f32>,
    /// Lets the pane cover the main view while the window is narrow.
    pub(super) over: bool,
    _resized: Subscription,
}

impl Area {
    pub(super) fn new(cx: &mut Context<Workbench>) -> Self {
        let layout = cx.new(|_| ResizableState::default());
        let resized = cx.subscribe(&layout, |this, layout, _: &ResizablePanelEvent, cx| {
            if let Some(width) = layout.read(cx).sizes().get(1) {
                let width = f32::from(*width).round();
                let _ = this.db.set_setting(WIDTH_KEY, &width.to_string());
            }
        });
        Self {
            layout,
            width: None,
            over: false,
            _resized: resized,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Place {
    Hidden,
    Beside,
    /// Instead of the main view.
    Over,
}

fn place(shown: bool, over: bool, window_width: f32) -> Place {
    match (shown, window_width < NARROW) {
        (false, _) => Place::Hidden,
        (true, false) => Place::Beside,
        (true, true) if over => Place::Over,
        (true, true) => Place::Hidden,
    }
}

/// The saved width, or the usual one.
fn saved_width(saved: Option<String>) -> f32 {
    saved
        .and_then(|w| w.parse::<f32>().ok())
        .filter(|w| w.is_finite())
        .map_or(WIDTH, |w| w.max(MIN_WIDTH))
}

fn window_width(window: &Window) -> f32 {
    window.viewport_size().width.into()
}

impl Workbench {
    fn pane_place(&self, window: &Window) -> Place {
        if self.screen != Screen::Workbench || self.zen_shown() {
            return Place::Hidden;
        }
        place(self.panes.shown, self.panes.area.over, window_width(window))
    }

    pub(crate) fn pane_visible(&self, window: &Window) -> bool {
        self.pane_place(window) != Place::Hidden
    }

    pub(crate) fn toggle_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.pane_place(window) {
            Place::Beside => self.panes.shown = false,
            // It comes back by itself when the window is wide enough.
            Place::Over => self.panes.area.over = false,
            Place::Hidden => {
                self.screen = Screen::Workbench;
                self.panes.shown = true;
                self.panes.area.over = true;
                self.pane_opened(window, cx);
            }
        }
        cx.notify();
    }

    /// The main view, with the pane next to it when that is shown.
    pub(crate) fn beside_pane(
        &mut self,
        main: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let place = self.pane_place(window);
        if window_width(window) >= NARROW {
            self.panes.area.over = false;
        }
        self.tell_pane_visible(place != Place::Hidden && !self.pane_covered());
        self.follow_project(window, cx);
        self.follow_app(cx);
        match place {
            Place::Hidden => main,
            Place::Over => self.view_pane(true, window, cx),
            Place::Beside => {
                let width = *self.panes.area.width.get_or_insert_with(|| {
                    saved_width(self.db.get_setting(WIDTH_KEY).ok().flatten())
                });
                let most = (window_width(window) - RAIL - MIN_MAIN).max(MIN_WIDTH);
                let pane = self.view_pane(false, window, cx);
                h_resizable("pane-area")
                    .with_state(&self.panes.area.layout)
                    .child(
                        resizable_panel()
                            .size_range(px(MIN_MAIN)..Pixels::MAX)
                            .child(main),
                    )
                    .child(
                        resizable_panel()
                            .size(px(width))
                            .size_range(px(MIN_WIDTH)..px(most))
                            .fixed()
                            .child(pane),
                    )
                    .into_any_element()
            }
        }
    }

    /// The program need not draw what nobody sees.
    fn tell_pane_visible(&mut self, visible: bool) {
        let Some(r) = &mut self.panes.running else {
            return;
        };
        if std::mem::replace(&mut r.visible, visible) != visible {
            if !visible {
                self.panes.with_canvas(super::canvas::Canvas::hide);
            }
            self.panes.send(if visible {
                ToProgram::Shown
            } else {
                ToProgram::Hidden
            });
        }
    }

    fn view_pane(&mut self, over: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let close = if over {
            icon_button("pane-back", IconName::ArrowLeft, "Back to the main view")
        } else {
            icon_button("pane-hide", IconName::PanelRightClose, "Hide the pane")
        }
        .on_click(cx.listener(|this, _, window, cx| this.toggle_pane(window, cx)));
        let running = self.panes.running.as_ref();
        let restart = running.map(|_| {
            icon_button(
                "pane-restart",
                IconName::RefreshCw,
                "Start the program again",
            )
            .on_click(cx.listener(|this, _, window, cx| this.pane_again(window, cx)))
        });
        // Left of the other: nothing moves under the mouse when it is gone.
        let stop = running.filter(|r| !r.ended() && !r.stopping).map(|_| {
            icon_button("pane-stop", IconName::Square, "Stop the program")
                .on_click(cx.listener(|this, _, _, cx| this.stop_pressed(cx)))
        });
        let title = div()
            .flex_1()
            .min_w_0()
            .flex()
            .child(self.pane_menu(&theme, cx));
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(40.))
            .px_2()
            .border_b_1()
            .border_color(theme.border)
            .map(|d| {
                let mark = self.view_tools_mark(&theme, cx);
                if over {
                    let d = d.child(close).child(title).children(mark);
                    d.children(stop).children(restart)
                } else {
                    let d = d.child(title).children(mark);
                    d.children(stop).children(restart).child(close)
                }
            });
        let mut notice = self.pane_problem();
        let instead = self.view_instead(&theme, cx);
        let body = match &self.panes.running {
            _ if instead.is_some() => div().size_full().children(instead).into_any_element(),
            Some(r) if r.canvas.is_some() => {
                notice = notice.or(r.notice());
                self.view_pane_canvas(window, cx)
            }
            Some(r) if r.view.is_some() => {
                // Its last content stays, but nothing answers any more.
                notice = notice.or(r.notice());
                self.view_pane_widgets(window, cx)
            }
            Some(r) => empty_state(
                IconName::Frame,
                r.title.clone(),
                r.notice().unwrap_or_else(|| r.note.clone()),
                &theme,
            )
            .into_any_element(),
            None => self.view_no_program(&theme, cx),
        };
        div()
            .id("pane")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .when(!over, |d| d.border_l_1().border_color(theme.border))
            .child(header)
            .children(notice.map(|why| {
                div()
                    .flex_none()
                    .px_3()
                    .pt_3()
                    .child(banner(why, theme.warning))
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(self.pane_size_probe(cx))
                    .child(body),
            )
            .children(self.view_offer(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_narrow_window_shows_the_pane_only_when_asked() {
        assert_eq!(place(true, false, 1400.), Place::Beside);
        assert_eq!(place(true, false, 900.), Place::Hidden);
        assert_eq!(place(true, true, 900.), Place::Over);
        assert_eq!(place(false, true, 900.), Place::Hidden);
        assert_eq!(place(false, true, 1400.), Place::Hidden);
    }

    #[core::prelude::v1::test]
    fn a_broken_width_is_not_used() {
        assert_eq!(saved_width(None), WIDTH);
        assert_eq!(saved_width(Some("abc".into())), WIDTH);
        assert_eq!(saved_width(Some("NaN".into())), WIDTH);
        assert_eq!(saved_width(Some("-5".into())), MIN_WIDTH);
        assert_eq!(saved_width(Some("612".into())), 612.);
    }
}
