//! Screenshots as the agent gets them: scaled down, and points on them mapped back.
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::RgbImage;

/// Longest side of a picture. Larger ones cost more and are scaled down by the model anyway.
const MAX_SIDE: u32 = 1568;

/// A part of a screenshot, in the agent's pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The size a screen of `width` x `height` is shown to the agent in.
pub fn shown_size(width: u32, height: u32) -> (u32, u32) {
    let scale = f64::from(MAX_SIDE) / f64::from(width.max(height).max(1));
    if scale >= 1.0 {
        return (width.max(1), height.max(1));
    }
    let side = |v: u32| ((f64::from(v) * scale).round() as u32).max(1);
    (side(width), side(height))
}

/// Turns a point on the picture into fractions of the screen (the middle of that pixel).
pub fn fraction(point: (f64, f64), shown: (u32, u32)) -> Result<(f64, f64), String> {
    let (w, h) = (f64::from(shown.0), f64::from(shown.1));
    let inside = |v: f64, max: f64| v.is_finite() && v >= 0.0 && v < max;
    if !inside(point.0, w) || !inside(point.1, h) {
        return Err(format!(
            "({}, {}) is outside the screenshot, which is {}x{}",
            point.0, point.1, shown.0, shown.1
        ));
    }
    let middle = |v: f64, max: f64| ((v.floor() + 0.5) / max).min(1.0);
    Ok((middle(point.0, w), middle(point.1, h)))
}

/// The picture for the agent: the whole screen, or `region` of it enlarged.
pub fn prepare(screen: &RgbImage, region: Option<Region>) -> Result<RgbImage, String> {
    let shown = shown_size(screen.width(), screen.height());
    let Some(r) = region else {
        return Ok(resize(screen, shown));
    };
    if ![r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite())
        || r.width < 1.0
        || r.height < 1.0
    {
        return Err("the region needs a width and height of at least 1".into());
    }
    let scale = f64::from(screen.width()) / f64::from(shown.0);
    let start = |v: f64, max: u32| ((v.max(0.0) * scale) as u32).min(max - 1);
    let (x, y) = (start(r.x, screen.width()), start(r.y, screen.height()));
    let size = |v: f64, from: u32, max: u32| ((v * scale).ceil() as u32).clamp(1, max - from);
    let (w, h) = (
        size(r.width, x, screen.width()),
        size(r.height, y, screen.height()),
    );
    let part = imageops::crop_imm(screen, x, y, w, h).to_image();
    // Small text is easier to read enlarged.
    let grow = (f64::from(MAX_SIDE) / f64::from(w.max(h))).min(2.0);
    let side = |v: u32| ((f64::from(v) * grow).round() as u32).max(1);
    Ok(resize(&part, (side(w), side(h))))
}

fn resize(picture: &RgbImage, size: (u32, u32)) -> RgbImage {
    if picture.dimensions() == size {
        return picture.clone();
    }
    imageops::resize(picture, size.0, size.1, FilterType::Triangle)
}

/// JPEG as base64.
pub fn encode(picture: &RgbImage) -> Result<String, String> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 85)
        .encode_image(picture)
        .map_err(|e| format!("could not encode the screenshot: {e}"))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_screens_are_scaled_down() {
        assert_eq!(shown_size(2560, 1440), (1568, 882));
        assert_eq!(shown_size(1440, 2560), (882, 1568));
        assert_eq!(shown_size(1280, 800), (1280, 800));
    }

    #[test]
    fn points_map_to_the_middle_of_their_pixel() {
        assert_eq!(fraction((0.0, 0.0), (100, 50)).unwrap(), (0.005, 0.01));
        assert_eq!(fraction((99.0, 49.0), (100, 50)).unwrap(), (0.995, 0.99));
        for bad in [(100.0, 0.0), (0.0, 50.0), (-1.0, 0.0), (f64::NAN, 0.0)] {
            assert!(fraction(bad, (100, 50)).is_err());
        }
    }

    #[test]
    fn regions_are_cut_out_and_enlarged() {
        let screen = RgbImage::from_fn(3136, 1764, |x, _| image::Rgb([(x >= 1568) as u8 * 255; 3]));
        let region = |x, width| Region {
            x,
            y: 0.0,
            width,
            height: 100.0,
        };
        // Right half of the picture: all white, 200 real pixels enlarged twice.
        let part = prepare(&screen, Some(region(784.0, 100.0))).unwrap();
        assert_eq!(part.dimensions(), (400, 400));
        assert!(part.pixels().all(|p| p.0 == [255; 3]));
        // Past the edge is cut off, an empty one refused.
        assert!(prepare(&screen, Some(region(1500.0, 900.0))).is_ok());
        assert!(prepare(&screen, Some(region(0.0, 0.0))).is_err());
        assert_eq!(prepare(&screen, None).unwrap().dimensions(), (1568, 882));
    }
}
