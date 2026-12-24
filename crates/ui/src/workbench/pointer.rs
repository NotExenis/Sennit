//! The assistant's own pointer: it flies to what the assistant is about to use, so the user can
//! follow it. Only a picture on top of everything that lets every click through; the user's mouse
//! stays theirs. Needs a desktop that lets such a window exist (Wayland with layer shell; not
//! GNOME). Elsewhere there is none.
use agents::pilot::Spot;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// How long it stays after the last thing it did.
const LINGER: Duration = Duration::from_millis(1400);
/// And after it showed the user something.
const EXPLAIN: Duration = Duration::from_secs(6);

/// Shows the pointer wherever `spots` says, until the sender is gone.
pub(super) fn follow(mut spots: watch::Receiver<Option<Spot>>, cx: &mut App) {
    if !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return;
    }
    cx.spawn(async move |cx| {
        let mut shown: Option<(WindowHandle<Pointer>, DisplayId)> = None;
        let mut stay = LINGER;
        loop {
            // Once it has done nothing for a while it goes away, and its window with it.
            let changed = match shown {
                None => spots.changed().await.is_ok(),
                Some(_) => {
                    let late = cx.background_executor().timer(stay);
                    tokio::select! {
                        next = spots.changed() => next.is_ok(),
                        _ = late => {
                            if let Some((window, _)) = shown.take() {
                                window.update(cx, |_, w, _| w.remove_window()).ok();
                            }
                            continue;
                        }
                    }
                }
            };
            if !changed {
                break;
            }
            let Some(spot) = *spots.borrow_and_update() else {
                continue;
            };
            stay = if spot.stay { EXPLAIN } else { LINGER };
            let at = point(px(spot.x as f32), px(spot.y as f32));
            let display = cx.update(|cx| {
                let all = cx.displays();
                let on = all.iter().find(|d| d.bounds().contains(&at));
                on.map(|d| (d.id(), d.bounds()))
            });
            let Some((id, bounds)) = display else {
                continue;
            };
            let to = at - bounds.origin;
            if let Some((window, _)) = shown.filter(|(_, on)| *on == id) {
                window.update(cx, |p, _, cx| p.fly(to, cx)).ok();
                continue;
            }
            // Another screen: a new window, coming in from the side it left.
            if let Some((window, _)) = shown.take() {
                window.update(cx, |_, w, _| w.remove_window()).ok();
            }
            let opening = cx.update(|cx| open(id, bounds, to, cx));
            match opening.await {
                Ok(window) => shown = Some((window, id)),
                Err(e) => {
                    eprintln!("the assistant's pointer cannot be shown here: {e}");
                    break;
                }
            }
        }
        if let Some((window, _)) = shown {
            window.update(cx, |_, w, _| w.remove_window()).ok();
        }
    })
    .detach();
}

#[cfg(target_os = "linux")]
fn open(
    display: DisplayId,
    bounds: Bounds<Pixels>,
    to: Point<Pixels>,
    cx: &mut App,
) -> Task<Result<WindowHandle<Pointer>>> {
    use gpui_kit::layer_shell::*;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: bounds.size,
        })),
        display_id: Some(display),
        titlebar: None,
        focus: false,
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: "sennit-pointer".into(),
            layer: Layer::Overlay,
            anchor: Anchor::all(),
            // Over panels too.
            exclusive_zone: Some(px(-1.)),
            keyboard_interactivity: KeyboardInteractivity::None,
            ..Default::default()
        }),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(crate::brand::APP_ID.into()),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        window.set_input_region(Some(&[]));
        // From the middle of the side the bubble is on: it is where the assistant lives.
        let from = point(bounds.size.width * 0.9, bounds.size.height * 0.35);
        cx.new(|_| Pointer {
            flight: Flight::new(from, to),
        })
    })
}

#[cfg(not(target_os = "linux"))]
fn open(
    _: DisplayId,
    _: Bounds<Pixels>,
    _: Point<Pixels>,
    _: &mut App,
) -> Task<Result<WindowHandle<Pointer>>> {
    Task::ready(Err(anyhow::anyhow!("not on this system")))
}

struct Pointer {
    flight: Flight,
}

impl Pointer {
    fn fly(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let from = self.flight.at(self.flight.start.elapsed());
        self.flight = Flight::new(from, to);
        cx.notify();
    }
}

/// A flight in an arc over the screen.
#[derive(Clone, Copy)]
struct Flight {
    from: Point<Pixels>,
    to: Point<Pixels>,
    start: Instant,
    time: Duration,
}

impl Flight {
    fn new(from: Point<Pixels>, to: Point<Pixels>) -> Self {
        let far = (to - from).magnitude() as f32;
        Self {
            from,
            to,
            start: Instant::now(),
            // Quick enough to be there when the press happens, or just after.
            time: Duration::from_millis((130. + far * 0.09).min(300.) as u64),
        }
    }

    fn part(&self, gone: Duration) -> f32 {
        (gone.as_secs_f32() / self.time.as_secs_f32()).min(1.)
    }

    fn at(&self, gone: Duration) -> Point<Pixels> {
        let t = self.part(gone);
        // Fast at the start, slow at the end.
        let t = 1. - (1. - t).powi(3);
        let line = self.to - self.from;
        let lift = (line.magnitude() as f32 * 0.12).min(70.);
        let arc = 4. * t * (1. - t) * lift;
        self.from + point(line.x * t, line.y * t - px(arc))
    }
}

impl Render for Pointer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        /// How long the ring around the place it arrived at grows.
        const RING: f32 = 0.45;
        let theme = cx.theme().clone();
        let gone = self.flight.start.elapsed();
        let at = self.flight.at(gone);
        let since = gone.as_secs_f32() - self.flight.time.as_secs_f32();
        let moving = since < RING;
        if moving {
            window.request_animation_frame();
        }
        let ring = (0. ..RING).contains(&since).then(|| {
            let t = since / RING;
            let size = px(14. + 34. * t);
            div()
                .absolute()
                .left(at.x - size / 2.)
                .top(at.y - size / 2.)
                .size(size)
                .rounded_full()
                .border_2()
                .border_color(theme.primary.opacity(1. - t))
        });
        let arrow = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                // An arrow whose tip is where it points.
                let shape = |by: f32| {
                    let p = |x: f32, y: f32| at + point(px(x * by), px(y * by));
                    let mut path = PathBuilder::fill();
                    path.move_to(p(0., 0.));
                    path.line_to(p(6.5, 21.));
                    path.line_to(p(10.5, 12.5));
                    path.line_to(p(19.5, 9.));
                    path.close();
                    path.build()
                };
                if let Ok(edge) = shape(1.) {
                    window.paint_path(edge, theme.background);
                }
                let mut inner = PathBuilder::fill();
                let p = |x: f32, y: f32| at + point(px(x), px(y));
                inner.move_to(p(2.2, 2.6));
                inner.line_to(p(6.9, 17.));
                inner.line_to(p(9.5, 11.5));
                inner.line_to(p(15.6, 9.));
                inner.close();
                if let Ok(inner) = inner.build() {
                    window.paint_path(inner, theme.primary);
                }
            },
        )
        .absolute()
        .size_full();
        div().size_full().relative().children(ring).child(arrow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn it_ends_exactly_where_it_should() {
        let to = point(px(400.), px(300.));
        let f = Flight::new(point(px(0.), px(0.)), to);
        assert_eq!(f.at(f.time), to);
        assert_eq!(f.at(f.time * 5), to);
        assert_eq!(f.at(Duration::ZERO), f.from);
        // Over the straight line, not under it.
        let half = f.at(f.time / 2);
        assert!(half.y < half.x * 0.75);
        assert!(f.time <= Duration::from_millis(300));
    }
}
