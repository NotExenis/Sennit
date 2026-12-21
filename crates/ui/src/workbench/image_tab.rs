//! Image files open in a tab that shows the picture instead of an editor. Only the header
//! is decoded up front (size and format); gpui decodes the pixels when it first draws.
use gpui_kit::component::*;
use gpui_kit::*;
use std::path::Path;
use std::sync::Arc;

/// File extensions opened as images. SVG is left out: it is text and usually edited.
const EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff",
];

pub(crate) fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// An image file shown in a tab.
pub struct ImageFile {
    pub image: Arc<Image>,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
}

impl ImageFile {
    /// "1920 × 1080  ·  PNG  ·  234 KB"
    pub(crate) fn summary(&self) -> String {
        let format = self.image.format.extension().to_ascii_uppercase();
        format!(
            "{} × {}  ·  {format}  ·  {}",
            self.width,
            self.height,
            human_size(self.bytes)
        )
    }
}

fn human_size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} bytes"),
        1024..1_048_576 => format!("{:.0} KB", bytes as f64 / 1024.),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
}

/// Reads an image's size and format from its contents (the extension is not trusted).
pub(crate) fn decode(bytes: Vec<u8>) -> Result<ImageFile, String> {
    let reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let format = match reader.format() {
        Some(image::ImageFormat::Png) => ImageFormat::Png,
        Some(image::ImageFormat::Jpeg) => ImageFormat::Jpeg,
        Some(image::ImageFormat::Gif) => ImageFormat::Gif,
        Some(image::ImageFormat::WebP) => ImageFormat::Webp,
        Some(image::ImageFormat::Bmp) => ImageFormat::Bmp,
        Some(image::ImageFormat::Ico) => ImageFormat::Ico,
        Some(image::ImageFormat::Tiff) => ImageFormat::Tiff,
        _ => return Err("This image format can't be shown.".into()),
    };
    let (width, height) = reader
        .into_dimensions()
        .map_err(|e| format!("Could not read the image: {e}"))?;
    let size = bytes.len();
    Ok(ImageFile {
        image: Arc::new(Image::from_bytes(format, bytes)),
        width,
        height,
        bytes: size,
    })
}

/// The tab body: the picture, scaled down to fit but never up, with its size above it.
pub(crate) fn view(file: &ImageFile, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(theme.background)
        .child(
            div()
                .flex_none()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .border_b_1()
                .border_color(theme.border)
                .child(file.summary()),
        )
        .child(
            div().flex_1().min_h_0().p_4().child(
                img(file.image.clone())
                    .size_full()
                    .object_fit(ObjectFit::ScaleDown)
                    .with_fallback({
                        let muted = theme.muted_foreground;
                        move || {
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child("Could not show this image.")
                                .into_any_element()
                        }
                    }),
            ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([10, 20, 30]));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[core::prelude::v1::test]
    fn knows_image_files_by_extension() {
        assert!(is_image(Path::new("a/logo.PNG")));
        assert!(is_image(Path::new("photo.jpeg")));
        assert!(!is_image(Path::new("icon.svg")));
        assert!(!is_image(Path::new("Makefile")));
    }

    #[core::prelude::v1::test]
    fn reads_size_and_format_from_the_contents() {
        let f = decode(png(30, 12)).unwrap();
        assert_eq!(
            (f.width, f.height, f.image.format),
            (30, 12, ImageFormat::Png)
        );
        assert!(f.summary().starts_with("30 × 12  ·  PNG  ·  "));
        assert!(decode(b"not an image".to_vec()).is_err());
    }

    #[core::prelude::v1::test]
    fn sizes_read_like_a_file_manager() {
        assert_eq!(human_size(512), "512 bytes");
        assert_eq!(human_size(240 * 1024), "240 KB");
        assert_eq!(human_size(3 * 1_048_576 + 524_288), "3.5 MB");
    }
}
