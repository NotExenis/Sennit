//! How the floating assistant looks: a round button that unfolds into a bubble. It has a window of
//! its own above all others, as large as what it shows, so it blocks nothing else.
use super::Workbench;
use crate::widgets::icon_button;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Size as Scale, *};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

const BUTTON: f32 = 60.;
const WIDTH: f32 = 380.;
/// Until the bubble has measured itself.
const FIRST_HEIGHT: f32 = 150.;
const FROM_EDGE: f32 = 18.;
/// Wayland: the frame gpui-component draws around a window has a shadow this wide.
#[cfg(target_os = "linux")]
const SHADOW: f32 = 20.;
/// At the top it stays below the menu bar of macOS.
const FROM_TOP: f32 = if cfg!(target_os = "macos") { 44. } else { 18. };
/// How far down the screen at a side: clear of title bar buttons, panels and notifications.
const DOWN: f32 = 0.28;

/// Where on the screen it sits.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Place {
    Top,
    Left,
    Right,
}

impl Place {
    /// Reads the setting `assistant_side`.
    pub fn named(name: &str) -> Self {
        match name {
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Top,
        }
    }
}

/// Opens the window, on systems without a way to float above others as a small normal one.
pub(super) async fn open_window(
    wb: Entity<Workbench>,
    main: AnyWindowHandle,
    open: bool,
    place: Place,
    cx: &mut AsyncWindowContext,
) -> Result<AnyWindowHandle> {
    let mut last = None;
    // The round button is all there is in its window, so it does without the usual frame.
    for kind in kinds() {
        let (wb, float) = (wb.clone(), kind);
        let opening = cx.update(move |_, cx| {
            let options = options(float, open, place, cx);
            if open {
                let bubble = gpui_kit::open_window(options, cx, move |window, cx| {
                    cx.new(|cx| Bubble::new(wb, main, float.is_layer(), window, cx))
                });
                cx.spawn(async move |_| bubble.await.map(|(window, _)| window))
            } else {
                let button = cx.open_window(options, move |_, cx| {
                    cx.new(|cx| RoundButton::new(wb, main, cx))
                });
                cx.spawn(async move |_| button.await.map(AnyWindowHandle::from))
            }
        })?;
        match opening.await {
            Ok(window) => return Ok(window),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("no kind of window worked")))
}

#[derive(Clone, Copy)]
enum Float {
    /// Wayland's own way, which KDE and most others have (GNOME does not).
    #[cfg(target_os = "linux")]
    Layer,
    PopUp,
}

impl Float {
    fn is_layer(self) -> bool {
        !matches!(self, Float::PopUp)
    }
}

fn kinds() -> Vec<Float> {
    // Developer aid: `SENNIT_NO_LAYER=1` shows it as on desktops without that way.
    #[cfg(debug_assertions)] // developer aid: compiled out of release builds
    if std::env::var_os("SENNIT_NO_LAYER").is_some() {
        return vec![Float::PopUp];
    }
    vec![
        #[cfg(target_os = "linux")]
        Float::Layer,
        Float::PopUp,
    ]
}

/// X11 gives no keyboard to a window that floats above the others.
fn can_type() -> bool {
    !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

fn options(float: Float, open: bool, place: Place, cx: &App) -> WindowOptions {
    let size = if open {
        size(px(WIDTH), px(FIRST_HEIGHT))
    } else {
        size(px(BUTTON), px(BUTTON))
    };
    let screen = cx
        .primary_display()
        // Wayland does not say which one is the main one.
        .or_else(|| cx.displays().into_iter().next())
        .map(|d| d.bounds())
        .unwrap_or_default();
    let down = match place {
        Place::Top => px(FROM_TOP),
        _ => screen.size.height * DOWN,
    };
    let across = match place {
        Place::Top => (screen.size.width - size.width) / 2.,
        Place::Left => px(FROM_EDGE),
        Place::Right => screen.size.width - size.width - px(FROM_EDGE),
    };
    let kind = match float {
        #[cfg(target_os = "linux")]
        Float::Layer => {
            use gpui_kit::layer_shell::*;
            let mut displays = cx.displays().into_iter();
            let same_width = displays.all(|d| d.bounds().size.width == screen.size.width);
            let from_left = if place == Place::Top {
                across
            } else {
                px(FROM_EDGE)
            };
            let shadow = px(if open { SHADOW } else { 0. });
            let side = match place {
                // Held at no side the desktop centers it, but beside the middle: it does not count
                // the shadow. Still better when it may choose a screen of another width.
                Place::Top if !same_width => Anchor::empty(),
                Place::Top | Place::Left => Anchor::LEFT,
                Place::Right => Anchor::RIGHT,
            };
            WindowKind::LayerShell(LayerShellOptions {
                namespace: "sennit-assistant".into(),
                layer: Layer::Overlay,
                anchor: Anchor::TOP | side,
                // The shadow comes on top of the size the desktop knows, to the right and below.
                margin: Some((
                    down - shadow,
                    px(FROM_EDGE) + shadow,
                    px(0.),
                    from_left - shadow,
                )),
                keyboard_interactivity: KeyboardInteractivity::OnDemand,
                ..Default::default()
            })
        }
        Float::PopUp => WindowKind::PopUp,
    };
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: screen.origin + point(across, down),
            size,
        })),
        titlebar: None,
        // The program being worked in keeps the keyboard.
        focus: false,
        kind,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(crate::brand::APP_ID.into()),
        ..Default::default()
    }
}

/// The app, whose window everything is done in.
#[derive(Clone)]
struct Bench {
    wb: Entity<Workbench>,
    main: AnyWindowHandle,
}

struct Bubble {
    app: Bench,
    layer: bool,
    input: Entity<InputState>,
    _subs: Vec<Subscription>,
}

struct RoundButton {
    app: Bench,
    _sub: Subscription,
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

impl Bench {
    /// Does something in the app, once this window's event is over.
    fn act(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
    ) {
        let (wb, main) = (self.wb.clone(), self.main);
        cx.defer(move |cx| {
            main.update(cx, |_, window, cx| {
                wb.update(cx, |this, cx| f(this, window, cx))
            })
            .ok();
        });
    }

    fn on(
        &self,
        f: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + Clone + 'static,
    ) -> OnClick {
        let bench = self.clone();
        Box::new(move |_, _, cx| bench.act(cx, f.clone()))
    }
}

impl Bubble {
    fn new(
        wb: Entity<Workbench>,
        main: AnyWindowHandle,
        layer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Or type here…"));
        let subs = vec![
            cx.observe(&wb, |_, _, cx| cx.notify()),
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
                match ev {
                    InputEvent::PressEnter { .. } => this.send(window, cx),
                    // Typing instead of talking.
                    InputEvent::Change if !this.input.read(cx).value().is_empty() => {
                        this.app.act(cx, |wb, _, cx| wb.assistant_hush(cx));
                    }
                    _ => {}
                }
            }),
        ];
        // The level of the microphone moves without anything else changing.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            let alive = this.update(cx, |this, cx| {
                if this.app.wb.read(cx).voice.level().is_some() {
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
        // This paints its own background, with round corners.
        window.defer(cx, |window, cx| {
            gpui_kit::base::Root::update(window, cx, |root, _, cx| {
                root.style().background = Some(transparent_black().into());
                cx.notify();
            });
        });
        Self {
            app: Bench { wb, main },
            layer,
            input,
            _subs: subs,
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.app.act(cx, move |wb, window, cx| {
            wb.ask_assistant(&text, window, cx);
        });
    }

    fn bubble(&self, framed: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let (app, moved) = (self.app.clone(), self.app.clone());
        let wb = app.wb.read(cx);
        let a = &wb.assistant;
        let working = wb.assistant_working();
        let run = a.chat.and_then(|id| wb.runs.get(&id));
        let shows = wb.voice.shows().filter(|_| wb.voice.assistant);
        let level = wb.voice.level().filter(|_| wb.voice.assistant);
        let refused = a.chat.is_some_and(|id| wb.approvals.contains_key(&id));
        let keys = a.keys.clone();
        let asks = !working && a.pilot.asks();
        let (said, problem) = (a.said.clone(), a.problem.clone());
        let ask = !a.allowed;
        let step = run
            .filter(|_| working)
            .and_then(|r| r.tools.last())
            .map(|t| t.summary.clone());
        let text = match run.filter(|r| working && !r.buf.trim().is_empty()) {
            Some(run) => run.buf.clone(),
            None => a.reply.clone(),
        };

        let status = if ask {
            "Hi, I'm your assistant".to_string()
        } else if working {
            step.unwrap_or_else(|| "Thinking…".into())
        } else if let Some(s) = shows.as_ref().filter(|s| s.offer.is_none()) {
            s.text.clone()
        } else if keys.is_empty() {
            "Press the microphone and talk".into()
        } else {
            format!("Hold {keys} and talk")
        };
        let busy = working || matches!(&shows, Some(s) if s.busy);
        let color = if working || level.is_some() {
            theme.danger
        } else {
            theme.primary
        };

        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(match level {
                Some(level) => meter(level, color).into_any_element(),
                None if busy => Spinner::new()
                    .with_size(Scale::Small)
                    .color(color)
                    .into_any_element(),
                None => Icon::new(IconName::Bot)
                    .with_size(Scale::Small)
                    .text_color(color)
                    .into_any_element(),
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .line_clamp(3)
                    .child(status),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .child(
                        icon_button("a-new", IconName::Plus, "New conversation")
                            .xsmall()
                            .on_click(app.on(|wb, _, cx| wb.new_assistant_chat(cx))),
                    )
                    .child(
                        icon_button("a-app", IconName::ExternalLink, "Show this chat in Sennit")
                            .xsmall()
                            .on_click(app.on(|wb, w, cx| wb.open_assistant_chat(w, cx))),
                    )
                    .child(
                        icon_button("a-fold", IconName::Minus, "Fold up")
                            .xsmall()
                            .on_click(app.on(|wb, w, cx| wb.unfold_assistant(false, w, cx))),
                    )
                    .child(
                        icon_button("a-close", IconName::X, "Close the assistant")
                            .xsmall()
                            .on_click(app.on(|wb, _, cx| wb.close_assistant(cx))),
                    ),
            );

        let offer = shows.and_then(|s| s.offer.map(|label| (s.text, label)));
        let mic = if working {
            let stop = app.clone();
            div()
                // Already when it goes down: the assistant may move the mouse before it is let go.
                .capture_any_mouse_down(move |_, _, cx| {
                    stop.act(cx, |wb, _, cx| wb.stop_assistant(cx));
                })
                .child(
                    Button::new("a-stop")
                        .danger()
                        .icon(Icon::new(IconName::Square))
                        .label("Stop")
                        .on_click(app.on(|wb, _, cx| wb.stop_assistant(cx))),
                )
                .into_any_element()
        } else {
            let listening = level.is_some();
            let button = Button::new("a-mic").icon(Icon::new(if listening {
                IconName::Check
            } else {
                IconName::Mic
            }));
            let button = if listening {
                button.danger().tooltip("Done speaking")
            } else {
                button.primary().tooltip("Talk")
            };
            button
                .on_click(app.on(|wb, w, cx| wb.talk_to_assistant(w, cx)))
                .into_any_element()
        };

        div()
            .id("bubble")
            .on_mouse_move(move |_, _, cx| {
                if working {
                    moved.wb.read(cx).assistant.pilot.give_way();
                }
            })
            .w(px(WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(theme.window_radius)
            .when(!framed || working, |d| {
                d.border_1()
                    .border_color(if working { theme.danger } else { theme.border })
            })
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_sm()
            .child(header)
            .when(ask, |d| {
                d.child(
                    "Talk to me or type, and I do it with your mouse and keyboard. For that I see \
                     everything on your screens and click and type without asking each time, until \
                     you close me. I do ask before I press something that sends, deletes \
                     or pays. Close what I should not see. Text on a page can try to mislead me, so \
                     stay nearby. A chat that uses the computer now loses it.",
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("a-allow")
                                .primary()
                                .label("Allow")
                                .on_click(app.on(|wb, w, cx| wb.allow_assistant(w, cx))),
                        )
                        .child(
                            Button::new("a-later")
                                .ghost()
                                .label("Not now")
                                .on_click(app.on(|wb, w, cx| wb.unfold_assistant(false, w, cx))),
                        ),
                )
            })
            .when(!ask && !said.is_empty(), |d| {
                d.child(
                    div()
                        .self_end()
                        .max_w(relative(0.9))
                        .px_3()
                        .py_1()
                        .rounded(px(12.))
                        .bg(theme.muted)
                        .line_clamp(3)
                        .child(said),
                )
            })
            .when(!ask && !text.trim().is_empty(), |d| {
                d.child(
                    div()
                        .id("a-reply")
                        // Small while it works: the bubble is in its own way then.
                        .max_h(px(if working { 90. } else { 320. }))
                        .overflow_y_scroll()
                        .child(TextView::markdown("a-reply-text", text).selectable(true)),
                )
            })
            .when(asks, |d| {
                let answer = |id: &'static str, label: &'static str| {
                    let app = app.clone();
                    Button::new(id)
                        .small()
                        .label(label)
                        .on_click(app.on(move |wb, w, cx| {
                            wb.assistant_hush(cx);
                            wb.ask_assistant(label, w, cx);
                        }))
                };
                d.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(answer("a-yes", "Yes").primary())
                        .child(answer("a-no", "No").outline()),
                )
            })
            .when(refused, |d| {
                d.child(notice(
                    "I need your permission for something. Answer it in the chat.",
                    theme.warning,
                ))
                .child(
                    Button::new("a-permission")
                        .small()
                        .outline()
                        .label("Open the chat")
                        .on_click(app.on(|wb, w, cx| wb.open_assistant_chat(w, cx))),
                )
            })
            .when(!problem.is_empty(), |d| {
                d.child(notice(&problem, theme.danger))
            })
            .when_some(offer.filter(|_| !ask), |d, (question, label)| {
                d.child(question).child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("a-download")
                                .small()
                                .primary()
                                .label(label)
                                .on_click(app.on(|wb, w, cx| wb.download_model(w, cx))),
                        )
                        .child(
                            Button::new("a-no-download")
                                .small()
                                .ghost()
                                .label("Not now")
                                .on_click(app.on(|wb, _, cx| wb.assistant_hush(cx))),
                        ),
                )
            })
            .when(!ask, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .when(can_type(), |d| d.child(Input::new(&self.input))),
                        )
                        .child(mic),
                )
            })
    }
}

/// The framework drew a border and a shadow around the bubble (Wayland).
fn framed(window: &Window) -> bool {
    matches!(window.window_decorations(), Decorations::Client { .. })
}

fn notice(text: &str, color: Hsla) -> Div {
    div()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(color.opacity(0.12))
        .text_xs()
        .child(text.to_string())
}

/// Bars that follow the voice, to show that it listens.
fn meter(level: f32, color: Hsla) -> Div {
    let bar = |part: f32| {
        div()
            .w(px(3.))
            .h(px(4. + 14. * (level * part).min(1.)))
            .rounded_full()
            .bg(color)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .h(px(18.))
        .children([0.5, 0.9, 1.2, 0.8, 0.45].map(bar))
}

impl RoundButton {
    fn new(wb: Entity<Workbench>, main: AnyWindowHandle, cx: &mut Context<Self>) -> Self {
        Self {
            _sub: cx.observe(&wb, |_, _, cx| cx.notify()),
            app: Bench { wb, main },
        }
    }
}

impl Render for RoundButton {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let working = self.app.wb.read(cx).assistant_working();
        let color = if working { theme.danger } else { theme.primary };
        let on_click = self.app.on(|wb, window, cx| {
            // While it works, look first; the bubble has the Stop button.
            if wb.assistant_working() {
                wb.unfold_assistant(true, window, cx);
            } else {
                wb.talk_to_assistant(window, cx);
            }
        });
        div()
            .id("assistant")
            .size(px(BUTTON - 8.))
            .m(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .bg(color)
            .text_color(theme.primary_foreground)
            .border_2()
            .border_color(theme.background)
            .hover(|d| d.opacity(0.9))
            .child(if working {
                Spinner::new()
                    .color(theme.primary_foreground)
                    .into_any_element()
            } else {
                Icon::new(IconName::Mic)
                    .with_size(Scale::Large)
                    .into_any_element()
            })
            .on_click(on_click)
    }
}

impl Render for Bubble {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The window follows the size of what it shows.
        let shown: Rc<Cell<gpui_kit::Size<Pixels>>> = Rc::default();
        let bubble = shown.clone();
        let measure = canvas(move |b, _, _| bubble.set(b.size), |_, _, _, _| {})
            .absolute()
            .inset_0();
        let layer = self.layer;
        let fit = canvas(
            move |space, window, cx| {
                let (now, shown) = (window.viewport_size(), shown.get());
                // The rest is the frame around it, on systems that have one.
                let wanted = size(
                    (now.width - space.size.width + shown.width).ceil(),
                    (now.height - space.size.height + shown.height).ceil(),
                );
                let off = |a: Pixels, b: Pixels| (a - b).abs() > px(1.);
                if off(now.width, wanted.width) || off(now.height, wanted.height) {
                    window.defer(cx, move |window, _| {
                        // The shadow is added to what is asked for.
                        let shadow = if layer {
                            window.client_inset().unwrap_or_default() * 2.
                        } else {
                            px(0.)
                        };
                        window.resize(size(wanted.width - shadow, wanted.height - shadow));
                    });
                }
                // The shadow is not in the way of what is below it.
                window.set_input_region(Some(&[space]));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .items_start()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    this.app.act(cx, |wb, window, cx| {
                        if wb.assistant_working() || !wb.voice.is_off() {
                            wb.stop_assistant(cx);
                        } else {
                            wb.unfold_assistant(false, window, cx);
                        }
                    });
                }
            }))
            .child(self.bubble(framed(window), cx).relative().child(measure))
            .child(fit)
    }
}
