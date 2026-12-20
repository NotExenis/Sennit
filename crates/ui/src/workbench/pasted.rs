//! Images pasted into the chat composer: saved as files in the app's data folder so they
//! can be attached like any other file and sent to the CLIs.
use agents::images::MAX_IMAGE_BYTES;
use gpui_kit::ImageFormat;
use std::path::{Path, PathBuf};

/// Longest side of a saved image; larger ones are scaled down (the vendors shrink them
/// anyway, and smaller files stay under the upload limit).
const MAX_SIDE: u32 = 2000;

/// The folder pasted images are kept in, inside the app's data folder.
pub(crate) const DIR: &str = "pasted-images";

/// Saves clipboard image bytes into `dir` as a PNG or JPEG file the CLIs accept, scaled
/// down if needed, and returns its path. Blocking: call on a background thread.
pub(crate) fn save(
    dir: &Path,
    format: ImageFormat,
    bytes: &[u8],
    id: u64,
) -> Result<PathBuf, String> {
    let (data, ext) = prepare(format, bytes)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not save the image: {e}"))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("pasted-{stamp}-{:08x}.{ext}", id as u32));
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, &data)
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Could not save the image: {e}")
        })?;
    Ok(path)
}

/// The bytes to store and their extension. Supported images that are small enough are
/// kept as they are; anything else is decoded, scaled down and re-encoded.
fn prepare(format: ImageFormat, bytes: &[u8]) -> Result<(Vec<u8>, &'static str), String> {
    let kept = match format {
        ImageFormat::Png => Some("png"),
        ImageFormat::Jpeg => Some("jpg"),
        ImageFormat::Gif => Some("gif"),
        ImageFormat::Webp => Some("webp"),
        _ => None,
    };
    let decoded = image::load_from_memory(bytes)
        .map_err(|_| "This kind of image cannot be attached (use PNG or JPEG).".to_string())?;
    let fits = decoded.width().max(decoded.height()) <= MAX_SIDE;
    if let Some(ext) = kept {
        if fits && bytes.len() as u64 <= MAX_IMAGE_BYTES {
            return Ok((bytes.to_vec(), ext));
        }
    }
    let img = if fits {
        decoded
    } else {
        decoded.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle)
    };
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("Could not convert the image: {e}"))?;
    if png.len() as u64 <= MAX_IMAGE_BYTES {
        return Ok((png, "png"));
    }
    // A photo-like picture: JPEG is far smaller.
    let mut jpg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 85)
        .encode_image(&img.to_rgb8())
        .map_err(|e| format!("Could not convert the image: {e}"))?;
    if jpg.len() as u64 > MAX_IMAGE_BYTES {
        return Err("The image is too large to attach.".into());
    }
    Ok((jpg, "jpg"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 30, 30]));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[core::prelude::v1::test]
    fn small_supported_images_are_kept_as_they_are() {
        let bytes = png(40, 30);
        let (out, ext) = prepare(ImageFormat::Png, &bytes).unwrap();
        assert_eq!((out, ext), (bytes, "png"));
    }

    #[core::prelude::v1::test]
    fn large_images_are_scaled_down() {
        let (out, ext) = prepare(ImageFormat::Png, &png(4000, 1000)).unwrap();
        assert_eq!(ext, "png");
        let img = image::load_from_memory(&out).unwrap();
        assert_eq!((img.width(), img.height()), (2000, 500));
    }

    #[core::prelude::v1::test]
    fn other_formats_become_png_and_garbage_is_refused() {
        let img = image::RgbImage::from_pixel(8, 8, image::Rgb([0, 0, 0]));
        let mut bmp = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)
            .unwrap();
        assert_eq!(prepare(ImageFormat::Bmp, &bmp).unwrap().1, "png");
        assert!(prepare(ImageFormat::Svg, b"<svg/>").is_err());
    }

    #[core::prelude::v1::test]
    fn saves_a_file_with_the_right_extension() {
        let dir = std::env::temp_dir().join(format!("ui-pasted-{}", std::process::id()));
        let path = save(&dir, ImageFormat::Png, &png(4, 4), 7).unwrap();
        assert_eq!(path.extension().unwrap(), "png");
        assert!(path.is_file());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }
}
