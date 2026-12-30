//! A pane the program draws itself: its frames, and the mouse and keyboard for it.
use super::super::Workbench;
use super::{decode, Panes, Picture};
use crate::keymap::LeaveCanvas;
use crate::shape::Corners as _;
use ::panes::{limits, Format, Mods, PointerKind, ToProgram};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::ops::Range;
use std::sync::Arc;

/// What the app remembers while a program draws its pane itself.
pub(super) struct Canvas {
    /// For screen readers.
    pub(super) label: SharedString,
    frames: Frames,
    pointer: Pointer,
    place: Place,
    focus: FocusHandle,
    /// What had the keyboard before the canvas.
    before: Option<FocusHandle>,
    /// What an input method shows before the text is finished.
    composing: String,
    _focus: [Subscription; 2],
}

impl Canvas {
    pub(super) fn new(label: String, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        // Reached with Tab too.
        let focus = cx.focus_handle().tab_stop(true);
        // The window counts: these also come when another program gets the keyboard.
        let on = cx.on_focus(&focus, window, |this, _, _| {
            this.panes.send(ToProgram::Focus { on: true })
        });
        let off = cx.on_blur(&focus, window, |this, _, cx| {
            this.panes.with_canvas(|c| {
                c.composing.clear();
                c.pointer.release()
            });
            this.panes.send(ToProgram::Focus { on: false });
            cx.notify();
        });
        Self {
            label: label.into(),
            frames: Frames::default(),
            pointer: Pointer::default(),
            place: Place::default(),
            focus,
            before: None,
            composing: String::new(),
            _focus: [on, off],
        }
    }

    /// The frame the user saw last. It never changes; a new one is another picture.
    pub(super) fn seen(&self) -> Option<&Arc<RenderImage>> {
        self.frames.seen.as_ref()
    }

    /// It goes off the screen: nothing stays unanswered or held down.
    pub(super) fn hide(&mut self) -> Vec<ToProgram> {
        let mut out = self.pointer.release();
        out.extend(self.pointer.leave(Modifiers::default()));
        out.extend(self.frames.skip());
        out
    }
}

/// The newest frame, and whether the program still waits for the answer to it.
#[derive(Default)]
struct Frames {
    picture: Option<Picture>,
    waiting: Option<u64>,
    /// The last one that was on the screen, for an offer: the newest may not be there yet.
    seen: Option<Arc<RenderImage>>,
}

fn drawn(seq: u64, shown: bool) -> ToProgram {
    ToProgram::Drawn { seq, shown }
}

impl Frames {
    /// Takes a frame, and answers those that are not going to be drawn.
    fn add(&mut self, seq: u64, picture: Picture, visible: bool) -> Vec<ToProgram> {
        let mut out: Vec<_> = self.skip().into_iter().collect();
        // Also while hidden: it is what the pane shows when it returns. The texture of the old
        // one goes with it.
        self.picture = Some(picture);
        if visible {
            self.waiting = Some(seq);
        } else {
            out.push(drawn(seq, false));
        }
        out
    }

    fn skip(&mut self) -> Option<ToProgram> {
        self.waiting.take().map(|seq| drawn(seq, false))
    }

    /// The frame is on the screen, in a canvas of this size.
    fn shown(&mut self, canvas: (u32, u32)) -> Option<ToProgram> {
        let picture = self.picture.as_ref()?;
        self.seen = Some(picture.image.clone());
        let size = picture.size();
        // No frame can fill a larger one.
        let fits = size == canvas || canvas.0.max(canvas.1) > limits::MAX_SIDE;
        self.waiting.take().map(|seq| drawn(seq, fits))
    }
}

/// Turns the bytes of a frame into a picture. Slow: for worker threads.
pub(super) fn decode_frame(
    mut bytes: Vec<u8>,
    format: Format,
    width: u32,
    height: u32,
) -> Result<Picture, String> {
    match format {
        Format::Png | Format::Jpeg => return decode(&bytes, format),
        Format::Bgra => {}
        Format::Rgba => ::panes::swap_red_blue(&mut bytes),
    }
    let pixels = image::RgbaImage::from_raw(width, height, bytes)
        .ok_or("The frame has fewer bytes than its size needs.")?;
    Ok(Picture {
        image: Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
    })
}

/// Where the canvas is in the window, in real pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Place {
    left: f32,
    top: f32,
    pub(super) size: (u32, u32),
    scale: f32,
}

impl Default for Place {
    fn default() -> Self {
        Self {
            left: 0.,
            top: 0.,
            size: (0, 0),
            scale: 1.,
        }
    }
}

impl Place {
    /// Rounds the edges like gpui, not the size: at 150% those can differ by a pixel.
    pub(super) fn of(bounds: Bounds<Pixels>, scale: f32) -> Self {
        let real = |at: Pixels| (f32::from(at) * scale - 0.5).ceil();
        let (left, top) = (real(bounds.left()), real(bounds.top()));
        let long = |from: f32, to: Pixels| (real(to) - from).max(0.) as u32;
        Self {
            left,
            top,
            size: (long(left, bounds.right()), long(top, bounds.bottom())),
            scale,
        }
    }

    /// A place in the window as a pixel of the frame, also outside of it.
    fn pixel(&self, at: Point<Pixels>) -> (f32, f32) {
        // Without the noise of dividing and multiplying by the scale.
        let along =
            |at: Pixels, start: f32| ((f32::from(at) * self.scale - start) * 100.).round() / 100.;
        (along(at.x, self.left), along(at.y, self.top))
    }

    /// Where a pixel of the frame is in the layout of the canvas.
    fn layout(&self, (x, y): (f32, f32)) -> Point<Pixels> {
        point(px(x / self.scale), px(y / self.scale))
    }

    /// Where a frame goes: each of its pixels on one of the screen, from the top left.
    fn frame(&self, (width, height): (u32, u32)) -> Bounds<Pixels> {
        let length = |real: f32| px(real / self.scale);
        Bounds::new(
            point(length(self.left), length(self.top)),
            size(length(width as f32), length(height as f32)),
        )
    }
}

fn mods(m: Modifiers) -> Mods {
    Mods {
        ctrl: m.control,
        shift: m.shift,
        alt: m.alt,
        cmd: m.platform,
    }
}

fn button_name(button: MouseButton) -> String {
    match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
        MouseButton::Navigate(NavigationDirection::Back) => "back",
        MouseButton::Navigate(NavigationDirection::Forward) => "forward",
    }
    .into()
}

/// What the program knows about the mouse. Every button that went down in the canvas comes up
/// once, whatever happens in between.
#[derive(Default)]
struct Pointer {
    held: Vec<MouseButton>,
    inside: bool,
    at: (f32, f32),
}

impl Pointer {
    fn message(
        &self,
        kind: PointerKind,
        button: Option<MouseButton>,
        clicks: usize,
        m: Modifiers,
    ) -> ToProgram {
        ToProgram::Pointer {
            kind,
            x: self.at.0,
            y: self.at.1,
            button: button.map(button_name),
            clicks,
            mods: mods(m),
        }
    }

    fn down(
        &mut self,
        button: MouseButton,
        at: (f32, f32),
        clicks: usize,
        m: Modifiers,
    ) -> Vec<ToProgram> {
        self.at = at;
        self.inside = true;
        // Its release got lost.
        let lost = self.up(button, at, 1, m);
        self.held.push(button);
        let down = self.message(PointerKind::Down, Some(button), clicks, m);
        lost.into_iter().chain([down]).collect()
    }

    fn up(
        &mut self,
        button: MouseButton,
        at: (f32, f32),
        clicks: usize,
        m: Modifiers,
    ) -> Option<ToProgram> {
        let held = self.held.iter().position(|b| *b == button)?;
        self.held.remove(held);
        self.at = at;
        Some(self.message(PointerKind::Up, Some(button), clicks, m))
    }

    fn moved(&mut self, at: (f32, f32), m: Modifiers) -> ToProgram {
        self.at = at;
        self.inside = true;
        self.message(PointerKind::Move, self.held.last().copied(), 0, m)
    }

    fn leave(&mut self, m: Modifiers) -> Option<ToProgram> {
        std::mem::take(&mut self.inside).then(|| self.message(PointerKind::Leave, None, 0, m))
    }

    /// Lets go of everything, where the mouse was last.
    fn release(&mut self) -> Vec<ToProgram> {
        let held = std::mem::take(&mut self.held);
        held.into_iter()
            .map(|b| self.message(PointerKind::Up, Some(b), 1, Modifiers::default()))
            .collect()
    }
}

impl Panes {
    fn canvas_mut(&mut self) -> Option<&mut Canvas> {
        self.running.as_mut()?.canvas.as_mut()
    }

    /// Changes the canvas, if there is one, and sends what comes of it.
    pub(super) fn with_canvas<M: IntoIterator<Item = ToProgram>>(
        &mut self,
        change: impl FnOnce(&mut Canvas) -> M,
    ) {
        let messages = self.canvas_mut().map(change);
        for message in messages.into_iter().flatten() {
            self.send(message);
        }
    }

    /// Widgets are shown instead, or nothing.
    pub(super) fn end_canvas(&mut self) {
        self.with_canvas(Canvas::hide);
        if let Some(r) = &mut self.running {
            r.canvas = None;
        }
    }

    fn mouse_moved(&mut self, e: &MouseMoveEvent) {
        self.with_canvas(|c| [c.pointer.moved(c.place.pixel(e.position), e.modifiers)]);
    }
}

impl Workbench {
    /// Takes in a decoded frame.
    pub(super) fn pane_frame(
        &mut self,
        seq: u64,
        picture: Result<Picture, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = &mut self.panes.running else {
            return;
        };
        let visible = r.visible;
        match picture {
            Ok(picture) if r.canvas.is_some() => {
                self.panes
                    .with_canvas(|c| c.frames.add(seq, picture, visible));
                if visible {
                    cx.notify();
                }
            }
            Ok(_) => self.panes.send(drawn(seq, false)),
            Err(text) => {
                r.log(&text);
                self.panes.send(ToProgram::Error { text });
                self.panes.send(drawn(seq, false));
            }
        }
    }

    pub(super) fn view_pane_canvas(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let me = cx.entity().downgrade();
        let Some(c) = self.panes.canvas_mut() else {
            return Empty.into_any_element();
        };
        let focused = c.focus.is_focused(window);
        if !focused {
            c.before = window.focused(cx);
        }
        let theme = cx.theme();
        let composing = (!c.composing.is_empty()).then(|| {
            let at = c.place.layout(c.pointer.at);
            div()
                .absolute()
                .left(at.x)
                .top(at.y)
                .px_1()
                .corners_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .underline()
                .child(c.composing.clone())
        });
        let picture = c.frames.picture.as_ref();
        let picture = picture.map(|p| (p.image.clone(), p.size()));
        let focus = c.focus.clone();
        div()
            .id("pane-canvas")
            .relative()
            .size_full()
            .overflow_hidden()
            .track_focus(&c.focus)
            .key_context("PaneCanvas")
            .role(Role::Canvas)
            .aria_label(c.label.clone())
            .on_action(cx.listener(|this, _: &LeaveCanvas, window, cx| {
                if let Some(c) = this.panes.canvas_mut() {
                    // When that is no longer on screen, `focus.rs` finds another place.
                    match c.before.take() {
                        Some(before) => window.focus(&before, cx),
                        None => window.blur(cx),
                    }
                }
            }))
            // Both go on from here: the system makes the text of a key only when nobody took it.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let k = &e.keystroke;
                this.panes.send(ToProgram::Key {
                    key: k.key.clone(),
                    down: true,
                    repeat: e.is_held,
                    mods: mods(k.modifiers),
                });
                if k.key == "v" && k.modifiers == Modifiers::secondary_key(cx) {
                    let text = cx.read_from_clipboard().and_then(|item| item.text());
                    if let Some(text) = text.filter(|t| !t.is_empty()) {
                        this.panes.send(ToProgram::Text { text });
                    }
                }
            }))
            .on_key_up(cx.listener(|this, e: &KeyUpEvent, _, _| {
                this.panes.send(ToProgram::Key {
                    key: e.keystroke.key.clone(),
                    down: false,
                    repeat: false,
                    mods: mods(e.keystroke.modifiers),
                });
            }))
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        let place = Place::of(bounds, window.scale_factor());
                        if let Some((image, size)) = picture {
                            let to = place.frame(size);
                            let _ = window.paint_image(to, to, Corners::default(), image, 0, false);
                        }
                        let hovered = window.is_window_hovered();
                        let after = me.clone();
                        me.update(cx, |this, _| {
                            this.panes.with_canvas(|c| {
                                c.place = place;
                                // No move tells that the mouse left the window.
                                let left = !hovered && c.pointer.held.is_empty();
                                left.then(|| c.pointer.leave(Modifiers::default()))
                                    .flatten()
                            });
                        })
                        .ok();
                        // Runs when the window has been given to the screen.
                        window.defer(cx, move |_, cx| {
                            after
                                .update(cx, |this, _| {
                                    this.panes.with_canvas(|c| c.frames.shown(c.place.size))
                                })
                                .ok();
                        });
                        let input = Typing {
                            workbench: me.clone(),
                            bounds,
                        };
                        window.handle_input(&focus, input, cx);
                        listen(me, focus, hitbox, window);
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(composing)
            .when(focused, |d| {
                // On top of the frame, which keeps its size.
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_2()
                        .border_color(theme.ring),
                )
            })
            .into_any_element()
    }
}

/// Passes on the mouse, for one frame of the window.
fn listen(me: WeakEntity<Workbench>, focus: FocusHandle, hitbox: Hitbox, window: &mut Window) {
    let holds = |this: &mut Workbench| {
        let c = this.panes.canvas_mut();
        c.is_some_and(|c| !c.pointer.held.is_empty())
    };
    let (this, over) = (me.clone(), hitbox.clone());
    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
        if !phase.bubble() || !over.is_hovered(window) {
            return;
        }
        window.focus(&focus, cx);
        window.prevent_default();
        cx.stop_propagation();
        this.update(cx, |this, _| {
            this.panes.with_canvas(|c| {
                let at = c.place.pixel(e.position);
                c.pointer.down(e.button, at, e.click_count, e.modifiers)
            })
        })
        .ok();
    });
    let this = me.clone();
    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
        if phase.capture() {
            this.update(cx, |this, _| {
                this.panes.with_canvas(|c| {
                    let at = c.place.pixel(e.position);
                    c.pointer.up(e.button, at, e.click_count, e.modifiers)
                })
            })
            .ok();
        }
    });
    let (this, over) = (me.clone(), hitbox.clone());
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
        let on_it = over.is_hovered(window) && !cx.has_active_drag();
        let taken = this.update(cx, |this, _| {
            if phase.capture() {
                if !holds(this) {
                    return false;
                }
                if e.pressed_button.is_some() {
                    this.panes.mouse_moved(e);
                    return true;
                }
                // It was let go where the app could not see it.
                this.panes.with_canvas(|c| c.pointer.release());
            } else if on_it {
                this.panes.mouse_moved(e);
            } else {
                this.panes.with_canvas(|c| c.pointer.leave(e.modifiers));
            }
            false
        });
        // While it is held, nothing else reacts to it.
        if taken.unwrap_or(false) {
            cx.stop_propagation();
        }
    });
    window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
        if !phase.bubble() || !hitbox.should_handle_scroll(window) {
            return;
        }
        cx.stop_propagation();
        let by = e.delta.pixel_delta(window.line_height());
        let scale = window.scale_factor();
        let (dx, dy) = (f32::from(by.x) * scale, f32::from(by.y) * scale);
        if (dx, dy) == (0., 0.) {
            return;
        }
        me.update(cx, |this, _| {
            this.panes.with_canvas(|c| {
                let (x, y) = c.place.pixel(e.position);
                [ToProgram::Wheel {
                    x,
                    y,
                    dx,
                    dy,
                    mods: mods(e.modifiers),
                }]
            })
        })
        .ok();
    });
}

/// Takes text from the keyboard and from input methods. The app does not know the text around
/// it, so to the system the canvas is an empty field, except for what is being composed.
struct Typing {
    workbench: WeakEntity<Workbench>,
    bounds: Bounds<Pixels>,
}

impl Typing {
    fn canvas<T>(&self, cx: &mut App, f: impl FnOnce(&mut Canvas) -> T) -> Option<T> {
        self.workbench
            .update(cx, |this, _| this.panes.canvas_mut().map(f))
            .ok()?
    }

    fn compose(&self, text: &str, cx: &mut App) {
        self.workbench
            .update(cx, |this, cx| {
                if let Some(c) = this.panes.canvas_mut() {
                    if c.composing != text {
                        c.composing = text.into();
                        cx.notify();
                    }
                }
            })
            .ok();
    }

    fn send(&self, text: &str, cx: &mut App) {
        // Enter and the like are keys only.
        if text.chars().all(char::is_control) {
            return;
        }
        let text = text.into();
        self.workbench
            .update(cx, |this, _| this.panes.send(ToProgram::Text { text }))
            .ok();
    }
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

impl InputHandler for Typing {
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        let end = self.canvas(cx, |c| utf16_len(&c.composing))?;
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&mut self, _: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        let end = self.canvas(cx, |c| utf16_len(&c.composing))?;
        (end > 0).then_some(0..end)
    }

    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        None
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut App,
    ) {
        self.compose("", cx);
        self.send(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut App,
    ) {
        self.compose(text, cx);
    }

    /// The system ends composing and keeps the text.
    fn unmark_text(&mut self, _: &mut Window, cx: &mut App) {
        if let Some(text) = self.canvas(cx, |c| c.composing.clone()) {
            self.compose("", cx);
            self.send(&text, cx);
        }
    }

    /// Where the user clicked last: only the program knows where its cursor is.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        let at = self.canvas(cx, |c| c.place.layout(c.pointer.at))?;
        Some(Bounds::new(
            self.bounds.origin + at,
            size(px(1.), window.line_height()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> Picture {
        let bytes = vec![0; limits::decoded(width, height)];
        decode_frame(bytes, Format::Bgra, width, height).unwrap()
    }

    #[core::prelude::v1::test]
    fn every_frame_is_answered_once() {
        let mut f = Frames::default();
        assert_eq!(f.add(1, picture(4, 2), true), []);
        // Too fast: only the newest is kept.
        assert_eq!(f.add(2, picture(4, 2), true), [drawn(1, false)]);
        assert_eq!(f.shown((4, 2)), Some(drawn(2, true)));
        let seen = f.seen.clone().unwrap();
        // Drawn again without a new one.
        assert_eq!(f.shown((4, 2)), None);
        // The pane has another size by now.
        assert_eq!(f.add(3, picture(4, 2), true), []);
        // Not on the screen yet, so an offer still means the one before.
        assert_eq!(f.seen.as_ref().unwrap().id, seen.id);
        assert_eq!(f.shown((5, 2)), Some(drawn(3, false)));
        // Hidden before it was drawn, and sent while hidden.
        assert_eq!(f.add(4, picture(4, 2), true), []);
        assert_eq!(f.skip(), Some(drawn(4, false)));
        assert_eq!(f.add(5, picture(6, 6), false), [drawn(5, false)]);
        assert_eq!(f.picture.as_ref().unwrap().size(), (6, 6));
        assert_eq!(f.shown((6, 6)), None);
        // No frame can be as large as this pane.
        assert_eq!(f.add(6, picture(6, 6), true), []);
        assert_eq!(f.shown((5000, 900)), Some(drawn(6, true)));
    }

    #[core::prelude::v1::test]
    fn raw_frames_get_the_order_gpui_wants() {
        let first = |format| {
            let p = decode_frame(vec![1, 2, 3, 4], format, 1, 1).unwrap();
            p.image.as_bytes(0).unwrap().to_vec()
        };
        assert_eq!(first(Format::Bgra), [1, 2, 3, 4]);
        assert_eq!(first(Format::Rgba), [3, 2, 1, 4]);
        assert!(decode_frame(vec![1], Format::Bgra, 1, 1).is_err());
    }

    #[core::prelude::v1::test]
    fn a_place_in_the_window_is_a_pixel_at_every_scale() {
        for scale in [1., 1.25, 1.5, 2.] {
            let bounds = Bounds::new(point(px(801.), px(73.)), size(px(419.), px(655.)));
            let place = Place::of(bounds, scale);
            assert_eq!((place.left.fract(), place.top.fract()), (0., 0.));
            // The mouse is on whole pixels of the screen.
            let on =
                |x: f32, y: f32| point(px((place.left + x) / scale), px((place.top + y) / scale));
            for at in [(0., 0.), (412., 230.), (-15., 2000.)] {
                assert_eq!(place.pixel(on(at.0, at.1)), at, "at {scale}");
            }
            let frame = place.frame(place.size);
            assert_eq!(Place::of(frame, scale), place, "at {scale}");
        }
    }

    #[core::prelude::v1::test]
    fn the_size_is_that_between_the_drawn_edges() {
        // From 1.5 to 4.5 pixels: gpui draws from 1 to 4.
        let bounds = Bounds::new(point(px(1.), px(0.)), size(px(2.), px(3.)));
        assert_eq!(Place::of(bounds, 1.5).size, (3, 4));
        assert_eq!(Place::of(Bounds::default(), 1.5).size, (0, 0));
    }

    fn kinds(messages: impl IntoIterator<Item = ToProgram>) -> Vec<(PointerKind, Option<String>)> {
        let kind = |m| match m {
            ToProgram::Pointer { kind, button, .. } => (kind, button),
            other => panic!("{other:?}"),
        };
        messages.into_iter().map(kind).collect()
    }

    #[core::prelude::v1::test]
    fn what_goes_down_comes_up_once() {
        let (none, left) = (Modifiers::default(), Some("left".to_string()));
        let mut p = Pointer::default();
        // A button that went down elsewhere.
        assert_eq!(p.up(MouseButton::Left, (1., 1.), 1, none), None);
        let down = p.down(MouseButton::Left, (1., 1.), 1, none);
        assert_eq!(kinds(down), [(PointerKind::Down, left.clone())]);
        let moved = p.moved((-9., 5000.), none);
        assert_eq!(kinds([moved]), [(PointerKind::Move, left.clone())]);
        p.down(MouseButton::Right, (2., 2.), 1, none);
        let right = Some("right".to_string());
        assert_eq!(
            kinds(p.release()),
            [(PointerKind::Up, left.clone()), (PointerKind::Up, right)]
        );
        assert_eq!(p.up(MouseButton::Left, (1., 1.), 1, none), None);
        assert_eq!(kinds(p.leave(none)), [(PointerKind::Leave, None)]);
        assert_eq!(p.leave(none), None);
        // The release of the first one got lost.
        p.down(MouseButton::Left, (1., 1.), 1, none);
        assert_eq!(
            kinds(p.down(MouseButton::Left, (1., 1.), 1, none)),
            [(PointerKind::Up, left.clone()), (PointerKind::Down, left)]
        );
    }
}
