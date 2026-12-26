//! Moving panels. Each panel (side bar, chat, terminal) has a small bar on top that can be
//! dragged. While it is dragged, every other panel becomes a drop target ("swap places"),
//! and thin targets at the left, right and bottom edges move it there instead. The result
//! is saved as settings (`crate::layout`).
use super::Workbench;
use crate::layout::{pick_target, Dock, DropTarget, Layout, Panel, Rect, ORDER_SETTING};
use gpui_kit::assets::IconName;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable, ResizableState};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// What is being dragged when a panel is moved.
#[derive(Clone)]
pub(crate) struct DraggedPanel(pub Panel);

/// The small label that follows the mouse while a panel is dragged.
/// The label that follows the pointer while a panel is dragged; `.1` = where the bar was grabbed.
struct PanelGhost(&'static str, Point<Pixels>);

impl Render for PanelGhost {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        crate::widgets::at_pointer(
            self.1,
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(theme.primary)
                .text_color(theme.primary_foreground)
                .text_xs()
                .shadow_md()
                .child(self.0),
        )
    }
}

/// Height of the bar on top of each panel.
const BAR_HEIGHT: f32 = 22.;
/// How close to the left, right or bottom edge the pointer must be to move a panel there.
const EDGE: f32 = 36.;

/// Starting width of a side dock. Developer aid (debug builds): `SENNIT_DOCK_WIDTH=<px>`
/// starts both side docks at that width, to check narrow panels.
fn side_dock_width(default: f32) -> f32 {
    #[cfg(debug_assertions)]
    if let Some(w) = std::env::var("SENNIT_DOCK_WIDTH")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
    {
        return w;
    }
    default
}

/// The border on the side of a docked panel that faces the editor.
pub(crate) fn edge_border(d: Div, dock: Dock) -> Div {
    match dock {
        Dock::Left => d.border_r_1(),
        Dock::Right => d.border_l_1(),
        Dock::Bottom => d.border_t_1(),
    }
}

impl Workbench {
    /// Where the panels are now.
    pub(crate) fn panel_layout(&self) -> Layout {
        Layout::from_values(
            &self.settings.text(Panel::Sidebar.setting()),
            &self.settings.text(Panel::Chat.setting()),
            &self.settings.text(Panel::Terminal.setting()),
            &self.panel_order,
        )
    }

    fn save_layout(&mut self, l: Layout) {
        for p in crate::layout::PANELS {
            self.settings
                .set(&self.db, p.setting(), l.dock_of(p).as_str());
        }
        self.panel_order = l.order_value();
        let _ = self.db.set_setting(ORDER_SETTING, &self.panel_order);
    }

    /// Makes sure a panel that was just placed is on screen.
    fn reveal_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        match panel {
            Panel::Sidebar => {
                self.sidebar_wanted = true;
                self.sidebar_closed = false;
            }
            Panel::Chat => self.show_chat_pane(),
            Panel::Terminal if !self.show_terminal => self.toggle_terminal(window, cx),
            Panel::Terminal => {}
        }
    }

    /// Puts a panel at the end of a dock and shows it there.
    pub(crate) fn move_panel(
        &mut self,
        panel: Panel,
        dock: Dock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panel_drag = None;
        let mut l = self.panel_layout();
        l.move_to(panel, dock);
        self.save_layout(l);
        self.reveal_panel(panel, window, cx);
        cx.notify();
    }

    /// The dragged panel takes the place of `target`, which moves to where it was.
    fn swap_panels(
        &mut self,
        dragged: Panel,
        target: Panel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panel_drag = None;
        let mut l = self.panel_layout();
        l.swap(dragged, target);
        self.save_layout(l);
        self.reveal_panel(dragged, window, cx);
        cx.notify();
    }

    /// Whether the side bar is on screen. With no folder open it stays away until the user
    /// opens it from the activity rail.
    pub(crate) fn sidebar_shown(&self) -> bool {
        !self.sidebar_closed && (self.workspace.is_some() || self.sidebar_wanted)
    }

    /// Whether the chat panel is on screen. The welcome screen (no file open) keeps it
    /// hidden until the user asks for it.
    pub(crate) fn chat_visible(&self) -> bool {
        self.show_chat && (!self.tabs.is_empty() || self.welcome_chat)
    }

    /// Makes sure the chat can be seen. The Agent view always shows it, and there the editor's
    /// own panel stays as the user left it.
    pub(crate) fn show_chat_pane(&mut self) {
        if !self.agent_view.active {
            self.open_chat_pane();
        }
    }

    /// Opens the editor's chat panel.
    pub(crate) fn open_chat_pane(&mut self) {
        self.show_chat = true;
        self.welcome_chat = true;
    }

    pub(crate) fn toggle_chat_pane(&mut self, cx: &mut Context<Self>) {
        if self.agent_view.active {
            // The chat itself is always there; the pane beside it is what can go.
            self.toggle_agent_changes(cx);
            return;
        }
        if self.chat_visible() {
            if self.tabs.is_empty() {
                self.welcome_chat = false;
            } else {
                self.show_chat = false;
            }
        } else {
            self.show_chat_pane();
        }
        cx.notify();
    }

    fn hide_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        match panel {
            Panel::Sidebar => self.sidebar_closed = true,
            Panel::Chat => {
                if self.chat_visible() {
                    self.toggle_chat_pane(cx);
                }
            }
            Panel::Terminal => self.show_terminal = false,
        }
        cx.notify();
    }

    /// The editor with the panels docked around it.
    pub(crate) fn view_docked(
        &mut self,
        chat_open: bool,
        terminal_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lay = self.panel_layout();
        let mut shown = Vec::new();
        if self.sidebar_shown() {
            shown.push(Panel::Sidebar);
        }
        if chat_open {
            shown.push(Panel::Chat);
        }
        if terminal_open {
            shown.push(Panel::Terminal);
        }
        self.shown_panels = shown.clone();
        let left = lay.in_dock(Dock::Left, &shown);
        let right = lay.in_dock(Dock::Right, &shown);
        let bottom = lay.in_dock(Dock::Bottom, &shown);
        // Saved split sizes belong to one arrangement; another one starts from defaults.
        let sig = format!("{left:?}{right:?}{bottom:?}");
        if sig != self.layout_sig {
            self.layout_sig = sig;
            self.layout = cx.new(|_| ResizableState::default());
            self.term_layout = cx.new(|_| ResizableState::default());
            self.dock_states = [
                cx.new(|_| ResizableState::default()),
                cx.new(|_| ResizableState::default()),
                cx.new(|_| ResizableState::default()),
            ];
        }

        let editor = self.view_editor(window, cx).into_any_element();
        let mut els: Vec<(Panel, AnyElement)> = Vec::new();
        for p in &shown {
            let body = match p {
                Panel::Sidebar => {
                    let _s = crate::perf::timer("view_sidebar", 3);
                    self.view_sidebar(window, cx).into_any_element()
                }
                Panel::Chat => self.view_chat(window, cx).into_any_element(),
                Panel::Terminal => self.view_terminal(window, cx),
            };
            let framed = self.panel_frame(*p, body, cx);
            els.push((*p, framed));
        }
        let mut take = |p: Panel| {
            let i = els.iter().position(|(q, _)| *q == p)?;
            Some(els.remove(i).1)
        };
        let mut stack = |panels: &[Panel], id: &'static str, state: &Entity<ResizableState>| {
            let mut parts: Vec<AnyElement> = panels.iter().filter_map(|p| take(*p)).collect();
            match parts.len() {
                0 => None,
                1 => parts.pop(),
                _ => {
                    let group = if id == "dock-bottom" {
                        h_resizable(id)
                    } else {
                        v_resizable(id)
                    };
                    Some(
                        parts
                            .into_iter()
                            .fold(group.with_state(state), |g, el| {
                                g.child(resizable_panel().size_range(px(120.)..px(4000.)).child(el))
                            })
                            .into_any_element(),
                    )
                }
            }
        };
        let left_el = stack(&left, "dock-left", &self.dock_states[0]);
        let right_el = stack(&right, "dock-right", &self.dock_states[1]);
        let bottom_el = stack(&bottom, "dock-bottom", &self.dock_states[2]);

        // A side bar alone keeps its own width; the chat needs more room.
        let sidebar_w = self.settings.int("sidebar_width") as f32;
        let side_width = |panels: &[Panel], default: f32| {
            if panels == [Panel::Sidebar] {
                sidebar_w
            } else {
                side_dock_width(default)
            }
        };
        let left_w = side_width(&left, 420.);
        let right_w = side_width(&right, 460.);
        // The chat needs room for its message box; a lone terminal can be shorter.
        let bottom_h = if bottom.contains(&Panel::Chat) {
            px(400.)
        } else {
            px(280.)
        };

        let center: AnyElement = match bottom_el {
            Some(b) => v_resizable("center")
                .with_state(&self.term_layout)
                .child(
                    resizable_panel()
                        .size_range(px(120.)..px(4000.))
                        .child(editor),
                )
                .child(
                    resizable_panel()
                        .size(bottom_h)
                        .size_range(px(100.)..px(1400.))
                        .child(b),
                )
                .into_any_element(),
            None => editor,
        };
        let mut panes = h_resizable("panes").with_state(&self.layout);
        if let Some(l) = left_el {
            panes = panes.child(
                resizable_panel()
                    .size(px(left_w))
                    .size_range(px(180.)..px(4000.))
                    .child(l),
            );
        }
        panes = panes.child(
            resizable_panel()
                .size_range(px(320.)..px(4000.))
                .child(center),
        );
        if let Some(r) = right_el {
            panes = panes.child(
                resizable_panel()
                    .size(px(right_w))
                    .size_range(px(180.)..px(4000.))
                    .child(r),
            );
        }
        let me = cx.entity().downgrade();
        let area_probe = canvas(
            move |bounds, _window, cx| {
                me.update(cx, |this, _| this.dock_area = bounds).ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .id("dock-area")
            .relative()
            .size_full()
            .child(area_probe)
            .child(panes)
            .on_drag_move(
                cx.listener(|this, e: &DragMoveEvent<DraggedPanel>, _w, cx| this.track_drop(e, cx)),
            )
            .on_drop(
                cx.listener(|this, d: &DraggedPanel, window, cx| this.drop_panel(d.0, window, cx)),
            )
            .children(self.view_drop_indicator(window, cx))
            .into_any_element()
    }

    /// A panel with its drag bar on top. Its area is recorded while painting, for the drop
    /// target hit test.
    fn panel_frame(&self, panel: Panel, body: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity().downgrade();
        let probe = canvas(
            move |bounds, _window, cx| {
                me.update(cx, |this, _| {
                    this.panel_rects.retain(|(p, _)| *p != panel);
                    this.panel_rects.push((panel, bounds));
                })
                .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(probe)
            .child(self.panel_bar(panel, cx))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// The thin bar on top of a panel: drag it to move the panel; × hides the panel.
    fn panel_bar(&self, panel: Panel, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let me = cx.entity().downgrade();
        let dragging = self.panel_drag == Some(panel) && cx.has_active_drag();
        div()
            .id(SharedString::from(format!("bar-{}", panel.name())))
            .group(SharedString::from(format!("bar-{}", panel.name())))
            .flex_none()
            .h(px(BAR_HEIGHT))
            .flex()
            .items_center()
            .gap_1()
            .pl_2()
            .pr_0p5()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.border)
            .cursor_grab()
            .when(dragging, |d| d.bg(theme.primary.opacity(0.15)))
            .hover(|s| s.bg(theme.list_hover))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(match panel {
                        Panel::Sidebar => match self.sidebar {
                            super::SidebarMode::Files => "Explorer",
                            super::SidebarMode::Search => "Search",
                            super::SidebarMode::Git => "Source Control",
                            super::SidebarMode::Chats => "Chats",
                        },
                        _ => panel.label(),
                    }),
            )
            .child(
                div()
                    .invisible()
                    .group_hover(SharedString::from(format!("bar-{}", panel.name())), |s| {
                        s.visible()
                    })
                    .child(
                        crate::widgets::icon_button(
                            SharedString::from(format!("bar-hide-{}", panel.name())),
                            IconName::X,
                            "Hide",
                        )
                        .xsmall()
                        .on_click(cx.listener(move |this, _, _w, cx| this.hide_panel(panel, cx))),
                    ),
            )
            .on_drag(DraggedPanel(panel), move |d, grab, _, cx| {
                me.update(cx, |this, cx| {
                    this.panel_drag = Some(d.0);
                    cx.notify();
                })
                .ok();
                cx.new(|_| PanelGhost(d.0.label(), grab))
            })
    }

    /// Follows the pointer while a panel is dragged and remembers what it would land on.
    fn track_drop(&mut self, e: &DragMoveEvent<DraggedPanel>, cx: &mut Context<Self>) {
        let Some(dragged) = self.panel_drag else {
            return;
        };
        self.dock_area = e.bounds;
        let panels: Vec<(Panel, Rect)> = self
            .panel_rects
            .iter()
            .filter(|(p, _)| self.shown_panels.contains(p))
            .map(|(p, b)| (*p, rect(*b)))
            .collect();
        let pos = e.event.position;
        let target = pick_target(
            (f32::from(pos.x), f32::from(pos.y)),
            rect(e.bounds),
            &panels,
            dragged,
            EDGE,
        );
        if target != self.drop_target {
            self.drop_target = target;
            cx.notify();
        }
    }

    fn drop_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        match self.drop_target.take() {
            Some(DropTarget::Edge(dock)) => self.move_panel(panel, dock, window, cx),
            Some(DropTarget::Swap(target)) => self.swap_panels(panel, target, window, cx),
            None => {
                self.panel_drag = None;
                cx.notify();
            }
        }
    }

    /// The one indicator for where the dragged panel would land: a rounded line along an
    /// edge, or a rounded outline inside the panel it would swap with. It eases in.
    fn view_drop_indicator(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Developer aid (debug builds): `SENNIT_DROP_PREVIEW=left|right|bottom|<panel>`
        // shows the indicator for that target without dragging (the terminal is "dragged").
        #[cfg(debug_assertions)]
        if let Ok(v) = std::env::var("SENNIT_DROP_PREVIEW") {
            self.panel_drag = Some(Panel::Terminal);
            self.drop_target = Dock::parse(&v)
                .map(DropTarget::Edge)
                .or_else(|| Panel::parse(&v).map(DropTarget::Swap));
            return self.drop_indicator(cx);
        }
        if !cx.has_active_drag() {
            // The drag ended. If the drop was not delivered to the area (a child that blocks
            // the mouse can swallow it), apply the target the pointer was on.
            if let (Some(p), Some(t)) = (self.panel_drag.take(), self.drop_target.take()) {
                match t {
                    DropTarget::Edge(dock) => self.move_panel(p, dock, window, cx),
                    DropTarget::Swap(other) => self.swap_panels(p, other, window, cx),
                }
            }
            return None;
        }
        self.drop_indicator(cx)
    }

    fn drop_indicator(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dragged = self.panel_drag?;
        let target = self.drop_target?;
        let theme = cx.theme().clone();
        let hi = theme.primary;
        let area = self.dock_area;
        let (aw, ah) = (f32::from(area.size.width), f32::from(area.size.height));
        let pill = |text: String| {
            div()
                .flex_none()
                .px_2p5()
                .py_1()
                .rounded_full()
                .bg(hi)
                .text_color(theme.primary_foreground)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .shadow_md()
                .child(text)
        };
        let anim =
            || Animation::new(std::time::Duration::from_millis(200)).with_easing(ease_out_quint());
        let el: AnyElement = match target {
            DropTarget::Edge(dock) => {
                const INSET: f32 = 6.;
                const THICK: f32 = 4.;
                let label = pill(format!(
                    "Move {} {}",
                    dragged.label().to_lowercase(),
                    dock.label().to_lowercase()
                ));
                let id = SharedString::from(format!("drop-edge-{}", dock.as_str()));
                match dock {
                    Dock::Left | Dock::Right => {
                        let half = (ah / 2.0 - INSET).max(0.);
                        let line = div()
                            .absolute()
                            .w(px(THICK))
                            .rounded_full()
                            .bg(hi)
                            .when(dock == Dock::Left, |d| d.left(px(INSET)))
                            .when(dock == Dock::Right, |d| d.right(px(INSET)));
                        let tag = div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .flex()
                            .items_center()
                            .child(label);
                        div()
                            .absolute()
                            .inset_0()
                            .child(line.with_animation(
                                SharedString::from(format!("{id}-line")),
                                anim(),
                                move |d, t| {
                                    let gap = INSET + half * (1. - t);
                                    d.top(px(gap)).bottom(px(gap)).opacity(t)
                                },
                            ))
                            .child(tag.with_animation(
                                SharedString::from(format!("{id}-tag")),
                                anim(),
                                move |d, t| {
                                    let off = px(INSET + THICK + 4. + 8. * t);
                                    let d = if dock == Dock::Left {
                                        d.left(off)
                                    } else {
                                        d.right(off)
                                    };
                                    d.opacity(t)
                                },
                            ))
                            .into_any_element()
                    }
                    Dock::Bottom => {
                        let half = (aw / 2.0 - INSET).max(0.);
                        let line = div()
                            .absolute()
                            .h(px(THICK))
                            .bottom(px(INSET))
                            .rounded_full()
                            .bg(hi);
                        let tag = div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(label);
                        div()
                            .absolute()
                            .inset_0()
                            .child(line.with_animation(
                                SharedString::from(format!("{id}-line")),
                                anim(),
                                move |d, t| {
                                    let gap = INSET + half * (1. - t);
                                    d.left(px(gap)).right(px(gap)).opacity(t)
                                },
                            ))
                            .child(tag.with_animation(
                                SharedString::from(format!("{id}-tag")),
                                anim(),
                                move |d, t| d.bottom(px(INSET + THICK + 4. + 8. * t)).opacity(t),
                            ))
                            .into_any_element()
                    }
                }
            }
            DropTarget::Swap(panel) => {
                let b = self.panel_rects.iter().find(|(p, _)| *p == panel)?.1;
                let x = f32::from(b.origin.x) - f32::from(area.origin.x);
                let y = f32::from(b.origin.y) - f32::from(area.origin.y);
                let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                const INSET: f32 = 8.;
                div()
                    .absolute()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .border_2()
                    .border_color(hi)
                    .bg(hi.opacity(0.08))
                    .child(pill(format!("Swap with {}", panel.label().to_lowercase())))
                    .with_animation(
                        SharedString::from(format!("drop-swap-{}", panel.name())),
                        anim(),
                        move |d, t| {
                            // Grows out from slightly smaller while fading in.
                            let inset = INSET + 14. * (1. - t);
                            d.left(px(x + inset))
                                .top(px(y + inset))
                                .w(px((w - 2. * inset).max(0.)))
                                .h(px((h - 2. * inset).max(0.)))
                                .opacity(t)
                        },
                    )
                    .into_any_element()
            }
        };
        Some(el)
    }
}

fn rect(b: Bounds<Pixels>) -> Rect {
    Rect {
        x: f32::from(b.origin.x),
        y: f32::from(b.origin.y),
        w: f32::from(b.size.width),
        h: f32::from(b.size.height),
    }
}
