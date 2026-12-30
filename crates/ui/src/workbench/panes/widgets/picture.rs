//! A picture of the program: fitted to the pane, zoomed and moved by the user, and which of its
//! pixels the mouse is on.
use super::super::super::Workbench;
use super::super::{Panes, Picture};
use super::Item;
use crate::shape::Corners as _;
use crate::widgets::icon_button;
use ::panes::ToProgram;
use gpui_kit::assets::IconName;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The title bar, the pane's own header and the status bar, which a picture cannot use.
const AROUND: f32 = 150.;
const MOST_ZOOM: f32 = 40.;
const ZOOM_STEP: f32 = 1.5;
/// A program hears where the mouse is at most this often.
const HOVER_EVERY: Duration = Duration::from_millis(100);

/// How wide a picture is drawn, in pixels of the layout: as large as there is room, but never
/// larger than its own pixels on the screen.
fn fitted_width(size: (u32, u32), scale: f32, most_height: f32) -> f32 {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    (w / scale).min(most_height * w / h)
}

/// Which part of a picture shows in its box. Places in the box count from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Zoom {
    times: f32,
    /// The top left corner of the picture, 0 or less.
    left: f32,
    top: f32,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            times: 1.,
            left: 0.,
            top: 0.,
        }
    }
}

impl Zoom {
    /// Without empty space beside the picture.
    fn inside(times: f32, left: f32, top: f32) -> Self {
        Self {
            times,
            left: left.clamp(1. - times, 0.),
            top: top.clamp(1. - times, 0.),
        }
    }

    /// Zooms by a factor. What is at `at` stays there.
    fn by(self, factor: f32, at: (f32, f32)) -> Self {
        let times = (self.times * factor).clamp(1., MOST_ZOOM);
        let grown = times / self.times;
        Self::inside(
            times,
            at.0 - (at.0 - self.left) * grown,
            at.1 - (at.1 - self.top) * grown,
        )
    }

    fn moved(self, x: f32, y: f32) -> Self {
        Self::inside(self.times, self.left + x, self.top + y)
    }

    /// The pixel of the picture at a place in the box, or none outside of it.
    fn pixel(self, at: (f32, f32), size: (u32, u32)) -> Option<(u32, u32)> {
        let along = |at: f32, start: f32, pixels: u32| {
            if !(0. ..1.).contains(&at) || pixels == 0 {
                return None;
            }
            let pixel = (at - start) / self.times * pixels as f32;
            Some((pixel as u32).min(pixels - 1))
        };
        Some((
            along(at.0, self.left, size.0)?,
            along(at.1, self.top, size.1)?,
        ))
    }
}

/// Where a place in the window is in a box.
fn place_in(bounds: Bounds<Pixels>, at: Point<Pixels>) -> (f32, f32) {
    let part = |at: Pixels, start: Pixels, size: Pixels| (at - start) / size.max(px(1.));
    (
        part(at.x, bounds.left(), bounds.size.width),
        part(at.y, bounds.top(), bounds.size.height),
    )
}

type At = Option<(u32, u32)>;

/// Passes on where the mouse is, not too often, and always the last place.
#[derive(Default)]
struct Hover {
    at: At,
    told: At,
    last: Option<Instant>,
    waiting: bool,
}

#[derive(Debug, PartialEq)]
enum Next {
    Tell,
    Wait(Duration),
    Nothing,
}

impl Hover {
    fn moved(&mut self, at: At, now: Instant) -> Next {
        self.at = at;
        if self.waiting || at == self.told {
            return Next::Nothing;
        }
        let since = self.last.map_or(HOVER_EVERY, |last| now - last);
        if since < HOVER_EVERY {
            self.waiting = true;
            return Next::Wait(HOVER_EVERY - since);
        }
        self.tell(now);
        Next::Tell
    }

    /// The wait is over. Whether there is something to tell.
    fn waited(&mut self, now: Instant) -> bool {
        self.waiting = false;
        let news = self.at != self.told;
        if news {
            self.tell(now);
        }
        news
    }

    fn tell(&mut self, now: Instant) {
        self.told = self.at;
        self.last = Some(now);
    }
}

/// What the app remembers about a picture while its widget is there.
#[derive(Default)]
pub(super) struct Shown {
    zoom: Zoom,
    /// Where it was drawn.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Where the mouse took hold of it, and how it was zoomed then.
    held: Option<((f32, f32), Zoom)>,
    hover: Hover,
}

/// The picture with this id is being moved.
struct Moving(SharedString);

struct NoPreview;
impl Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl Panes {
    fn picture_mut(&mut self, id: &str) -> Option<&mut Shown> {
        match self.running.as_mut()?.kept.items.get_mut(id)? {
            Item::Picture(shown) => Some(shown),
            _ => None,
        }
    }

    /// The pixel of a picture at a place in the window.
    fn pixel_at(&mut self, id: &str, at: Point<Pixels>) -> At {
        let size = self.running.as_ref()?.pictures.get(id)?.size();
        let shown = self.picture_mut(id)?;
        shown.zoom.pixel(place_in(shown.bounds.get(), at), size)
    }
}

impl Picture {
    pub(in crate::workbench::panes) fn size(&self) -> (u32, u32) {
        let size = self.image.size(0);
        (size.width.0.max(0) as u32, size.height.0.max(0) as u32)
    }
}

impl Workbench {
    fn zoom_picture(
        &mut self,
        id: &str,
        change: impl FnOnce(Zoom, Bounds<Pixels>) -> Zoom,
        cx: &mut Context<Self>,
    ) {
        if let Some(shown) = self.panes.picture_mut(id) {
            shown.zoom = change(shown.zoom, shown.bounds.get());
            cx.notify();
        }
    }

    fn hover_picture(&mut self, id: &SharedString, at: At, cx: &mut Context<Self>) {
        let Some(shown) = self.panes.picture_mut(id) else {
            return;
        };
        match shown.hover.moved(at, Instant::now()) {
            Next::Nothing => {}
            Next::Tell => self.tell_hover(id, at),
            Next::Wait(time) => {
                let id = id.clone();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(time).await;
                    this.update(cx, |this, _| {
                        let Some(shown) = this.panes.picture_mut(&id) else {
                            return;
                        };
                        if shown.hover.waited(Instant::now()) {
                            let at = shown.hover.at;
                            this.tell_hover(&id, at);
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    fn tell_hover(&self, id: &str, at: At) {
        self.panes.send(ToProgram::Hover { id: id.into(), at });
    }

    fn save_picture(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(image) = self
            .panes
            .running
            .as_ref()
            .and_then(|r| r.pictures.get(id))
            .map(|p| p.image.clone())
        else {
            return;
        };
        let dir = self.agent_cwd();
        let rx = cx.prompt_for_new_path(&dir, Some(&file_name(id)));
        cx.spawn(async move |this, cx| {
            let notice = match rx.await {
                Ok(Ok(Some(path))) => {
                    let to = path.clone();
                    let written = cx
                        .background_spawn(async move {
                            let png = to_png(&image)?;
                            std::fs::write(&to, png).map_err(|e| e.to_string())
                        })
                        .await;
                    match written {
                        Ok(()) => format!("Saved as {}.", path.display()),
                        Err(e) => format!("Could not save the picture: {e}"),
                    }
                }
                Ok(Err(_)) => "The system's file dialog is not available.".into(),
                _ => return,
            };
            this.update(cx, |this, cx| {
                this.info_notice = notice;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// A name for the file, without what paths and systems give a meaning.
fn file_name(id: &str) -> String {
    let name: String = id
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .take(60)
        .collect();
    let name = name.trim_matches('-');
    format!("{}.png", if name.is_empty() { "picture" } else { name })
}

/// Slow: for worker threads.
pub(in crate::workbench::panes) fn to_png(image: &Arc<RenderImage>) -> Result<Vec<u8>, String> {
    let size = image.size(0);
    let mut pixels = image.as_bytes(0).ok_or("the picture is empty")?.to_vec();
    // gpui has BGRA.
    ::panes::swap_red_blue(&mut pixels);
    let pixels = image::RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, pixels)
        .ok_or("the picture is incomplete")?;
    let mut png = Vec::new();
    pixels
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(png)
}

/// The picture, or the room for one that was not sent yet.
pub(super) fn view(
    id: &SharedString,
    hover: bool,
    picture: Option<&Picture>,
    shown: &Shown,
    window: &Window,
    cx: &Context<Workbench>,
) -> AnyElement {
    let theme = cx.theme();
    let Some(picture) = picture else {
        return div()
            .w_full()
            .h(px(120.))
            .flex()
            .items_center()
            .justify_center()
            .corners_md()
            .bg(theme.muted)
            .text_sm()
            .text_color(theme.muted_foreground)
            .child("No picture yet")
            .into_any_element();
    };
    let size = picture.size();
    let height = (f32::from(window.viewport_size().height) - AROUND).max(120.);
    let zoom = shown.zoom;
    let bounds = shown.bounds.clone();
    let element = |part: &str| SharedString::from(format!("pane-{id}-{part}"));
    let group = element("group");
    let with_id = |act: fn(&mut Workbench, &SharedString, &mut Context<Workbench>)| {
        let id = id.clone();
        cx.listener(move |this: &mut Workbench, _: &ClickEvent, _, cx| act(this, &id, cx))
    };
    let tools = div()
        .absolute()
        .top_1()
        .right_1()
        .flex()
        .corners_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        // Presses here are not meant for the picture.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(zoom.times <= 1., |d| {
            d.invisible().group_hover(group.clone(), |d| d.visible())
        })
        .child(
            icon_button(element("out"), IconName::ZoomOut, "Zoom out")
                .disabled(zoom.times <= 1.)
                .on_click(with_id(|this, id, cx| {
                    this.zoom_picture(id, |z, _| z.by(1. / ZOOM_STEP, (0.5, 0.5)), cx)
                })),
        )
        .child(
            icon_button(element("in"), IconName::ZoomIn, "Zoom in")
                .disabled(zoom.times >= MOST_ZOOM)
                .on_click(with_id(|this, id, cx| {
                    this.zoom_picture(id, |z, _| z.by(ZOOM_STEP, (0.5, 0.5)), cx)
                })),
        )
        .child(
            icon_button(element("fit"), IconName::Maximize, "Show all of it")
                .disabled(zoom.times <= 1.)
                .on_click(with_id(|this, id, cx| {
                    this.zoom_picture(id, |_, _| Zoom::default(), cx)
                })),
        )
        .child(
            icon_button(element("save"), IconName::Download, "Save picture as…")
                .on_click(with_id(|this, id, cx| this.save_picture(id, cx))),
        );
    let (scrolled, clicked, moved, left) = (id.clone(), id.clone(), id.clone(), id.clone());
    let (dragged, held) = (id.clone(), id.clone());
    let me = cx.entity().downgrade();
    div()
        .id(element("picture"))
        .group(group)
        .relative()
        .flex_none()
        .w_full()
        .max_w(px(fitted_width(size, window.scale_factor(), height)))
        .aspect_ratio(size.0.max(1) as f32 / size.1.max(1) as f32)
        .overflow_hidden()
        .child(
            canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(
            // Absolute, or gpui takes the size of the box from the picture.
            img(picture.image.clone())
                .absolute()
                .left(relative(zoom.left))
                .top(relative(zoom.top))
                .w(relative(zoom.times))
                .h(relative(zoom.times))
                .object_fit(ObjectFit::Fill),
        )
        .on_scroll(cx.listener(move |this, e: &ScrollEvent, window, cx| {
            if !e.modifiers.secondary(cx) && !e.modifiers.control {
                return;
            }
            cx.stop_propagation();
            let by = f32::from(e.delta.pixel_delta(window.line_height()).y);
            this.zoom_picture(
                &scrolled,
                |z, bounds| z.by((by / 300.).exp(), place_in(bounds, e.position)),
                cx,
            );
        }))
        .on_click(cx.listener(move |this, e: &ClickEvent, _, _| {
            if !e.standard_click() {
                return;
            }
            if let Some((x, y)) = this.panes.pixel_at(&clicked, e.position()) {
                this.panes.send(ToProgram::Point {
                    id: clicked.to_string(),
                    x,
                    y,
                });
            }
        }))
        .when(hover, |d| {
            d.on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                if !cx.has_active_drag() {
                    let at = this.panes.pixel_at(&moved, e.position);
                    this.hover_picture(&moved, at, cx);
                }
            }))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if !over {
                    this.hover_picture(&left, None, cx);
                }
            }))
        })
        .when(zoom.times > 1., |d| {
            d.cursor_grab()
                .on_drag(Moving(id.clone()), move |_, offset, _, cx| {
                    me.update(cx, |this, _| {
                        if let Some(shown) = this.panes.picture_mut(&held) {
                            let size = shown.bounds.get().size;
                            let from = place_in(Bounds::new(Point::default(), size), offset);
                            shown.held = Some((from, shown.zoom));
                        }
                    })
                    .ok();
                    cx.new(|_| NoPreview)
                })
                .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<Moving>, _, cx| {
                    if e.drag(cx).0 != dragged {
                        return;
                    }
                    let Some((from, zoom)) = this.panes.picture_mut(&dragged).and_then(|s| s.held)
                    else {
                        return;
                    };
                    let at = place_in(e.bounds, e.event.position);
                    this.zoom_picture(
                        &dragged,
                        |_, _| zoom.moved(at.0 - from.0, at.1 - from.1),
                        cx,
                    );
                }))
        })
        .child(tools)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (200, 100);

    #[core::prelude::v1::test]
    fn a_picture_is_never_drawn_larger_than_it_is() {
        assert_eq!(fitted_width((800, 400), 1., 1000.), 800.);
        // On a screen at 150% and 200% its pixels are still pixels of the screen.
        assert_eq!(fitted_width((900, 400), 1.5, 1000.), 600.);
        assert_eq!(fitted_width((800, 400), 2., 1000.), 400.);
        // A tall one is limited by the height.
        assert_eq!(fitted_width((500, 1000), 1., 600.), 300.);
    }

    #[core::prelude::v1::test]
    fn a_click_finds_its_pixel() {
        let fit = Zoom::default();
        assert_eq!(fit.pixel((0., 0.), SIZE), Some((0, 0)));
        assert_eq!(fit.pixel((0.5, 0.5), SIZE), Some((100, 50)));
        assert_eq!(fit.pixel((0.9999, 0.9999), SIZE), Some((199, 99)));
        for out in [(1., 0.5), (-0.01, 0.5), (0.5, 1.2), (f32::NAN, 0.)] {
            assert_eq!(fit.pixel(out, SIZE), None);
        }
        assert_eq!(fit.pixel((0.5, 0.5), (0, 0)), None);
    }

    #[core::prelude::v1::test]
    fn the_box_can_be_anywhere_and_of_any_size() {
        let bounds = Bounds::new(point(px(40.), px(20.)), size(px(100.), px(50.)));
        let at = place_in(bounds, point(px(65.), px(45.)));
        assert_eq!(at, (0.25, 0.5));
        assert_eq!(Zoom::default().pixel(at, SIZE), Some((50, 50)));
        // Before the first layout.
        let at = place_in(Bounds::default(), point(px(5.), px(5.)));
        assert_eq!(Zoom::default().pixel(at, SIZE), None);
    }

    #[core::prelude::v1::test]
    fn zooming_keeps_the_pixel_under_the_mouse() {
        let at = (0.25, 0.75);
        let mut zoom = Zoom::default();
        let before = zoom.pixel(at, SIZE);
        for _ in 0..4 {
            zoom = zoom.by(1.7, at);
            assert_eq!(zoom.pixel(at, SIZE), before);
        }
        // Back out again there is no empty space, whatever the place.
        assert_eq!(zoom.by(0.001, (0.9, 0.1)), Zoom::default());
        assert_eq!(Zoom::default().by(1e9, at).times, MOST_ZOOM);
    }

    #[core::prelude::v1::test]
    fn moving_stops_at_the_edges() {
        let zoom = Zoom::default().by(2., (0.5, 0.5));
        assert_eq!((zoom.left, zoom.top), (-0.5, -0.5));
        let corner = zoom.moved(9., 9.);
        assert_eq!(corner.pixel((0., 0.), SIZE), Some((0, 0)));
        let corner = zoom.moved(-9., -9.);
        assert_eq!(corner.pixel((0.9999, 0.9999), SIZE), Some((199, 99)));
        assert_eq!(Zoom::default().moved(0.3, -0.3), Zoom::default());
    }

    #[core::prelude::v1::test]
    fn hover_is_told_ten_times_a_second_and_ends_with_the_last_place() {
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);
        let mut hover = Hover::default();
        assert_eq!(hover.moved(Some((1, 1)), ms(0)), Next::Tell);
        assert_eq!(hover.moved(Some((1, 1)), ms(5)), Next::Nothing);
        assert_eq!(
            hover.moved(Some((2, 2)), ms(30)),
            Next::Wait(Duration::from_millis(70))
        );
        assert_eq!(hover.moved(Some((3, 3)), ms(60)), Next::Nothing);
        assert_eq!(hover.moved(None, ms(90)), Next::Nothing);
        assert!(hover.waited(ms(100)));
        assert_eq!(hover.told, None);
        // Back where it was when the wait ends: nothing new.
        assert!(matches!(hover.moved(Some((4, 4)), ms(120)), Next::Wait(_)));
        assert_eq!(hover.moved(None, ms(130)), Next::Nothing);
        assert!(!hover.waited(ms(200)));
        assert_eq!(hover.moved(Some((5, 5)), ms(201)), Next::Tell);
    }

    #[core::prelude::v1::test]
    fn ids_make_safe_file_names() {
        assert_eq!(file_name("map"), "map.png");
        assert_eq!(file_name("../a:b"), "a-b.png");
        assert_eq!(file_name("//"), "picture.png");
    }

    #[core::prelude::v1::test]
    fn a_saved_picture_has_the_colors_of_the_sent_one() {
        let pixels = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]));
        let mut sent = Vec::new();
        pixels
            .write_to(
                &mut std::io::Cursor::new(&mut sent),
                image::ImageFormat::Png,
            )
            .unwrap();
        let picture = super::super::super::decode(&sent, ::panes::Format::Png).unwrap();
        assert_eq!(picture.size(), (3, 2));
        let saved = image::load_from_memory(&to_png(&picture.image).unwrap()).unwrap();
        assert_eq!(saved.into_rgba8(), pixels);
    }
}
