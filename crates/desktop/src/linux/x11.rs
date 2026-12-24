//! X11 screenshots; input goes through `enigo` (XTest).
use crate::native::Place;
use crate::Result;
use enigo::{Coordinate, Enigo, Mouse};
use image::RgbImage;
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, ImageOrder, Window};
use x11rb::rust_connection::RustConnection;

pub fn prepare() {}

pub struct Screens {
    connection: RustConnection,
    root: Window,
}

fn failed(e: impl std::fmt::Display) -> String {
    format!("could not read the screen: {e}")
}

impl Screens {
    pub fn open() -> Result<Self> {
        let (connection, screen) = x11rb::connect(None).map_err(failed)?;
        let root = connection.setup().roots[screen].root;
        Ok(Self { connection, root })
    }

    /// The main screen is first.
    pub fn places(&self) -> Result<Vec<Place>> {
        let reply = self
            .connection
            .randr_get_monitors(self.root, true)
            .map_err(failed)?
            .reply()
            .map_err(failed)?;
        let mut monitors = reply.monitors;
        monitors.sort_by_key(|m| (!m.primary, m.x, m.y));
        Ok(monitors
            .iter()
            .map(|m| Place {
                x: m.x.into(),
                y: m.y.into(),
                width: m.width.into(),
                height: m.height.into(),
            })
            .collect())
    }

    pub fn capture(&self, screen: usize) -> Result<RgbImage> {
        let places = self.places()?;
        let p = places.get(screen).ok_or("there is no such screen")?;
        let (w, h) = (p.width, p.height);
        // Monitor sizes and places are 16 bits in the protocol, so these fit.
        let reply = self
            .connection
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                p.x as i16,
                p.y as i16,
                w as u16,
                h as u16,
                !0,
            )
            .map_err(failed)?
            .reply()
            .map_err(failed)?;
        let little = self.connection.setup().image_byte_order == ImageOrder::LSB_FIRST;
        if reply.depth < 24 || reply.data.len() < w as usize * h as usize * 4 {
            return Err(format!("a screen of {} bits is not supported", reply.depth));
        }
        let pixels = reply
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|b| {
                if little {
                    [b[2], b[1], b[0]]
                } else {
                    [b[1], b[2], b[3]]
                }
            })
            .collect();
        RgbImage::from_raw(w, h, pixels).ok_or_else(|| failed("wrong size"))
    }
}

pub fn move_mouse(enigo: &mut Enigo, x: i32, y: i32) -> Result<()> {
    enigo
        .move_mouse(x, y, Coordinate::Abs)
        .map_err(|e| format!("the system refused the input: {e}"))
}
