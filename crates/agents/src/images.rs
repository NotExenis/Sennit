//! Images sent with a prompt. Claude gets them inline in a stream-json user message;
//! Codex gets their paths as `--image` arguments.
use base64::Engine as _;
use serde_json::json;
use std::path::{Path, PathBuf};

/// Largest image file sent inline. Anthropic accepts at most 5 MB of base64 per image,
/// and base64 is 4/3 of the size.
pub const MAX_IMAGE_BYTES: u64 = 3_750_000;

/// The media type of an image the vendors accept, from the file extension.
pub fn media_type(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// Whether `path` names an image type the vendors accept (by extension only).
pub fn is_image(path: &Path) -> bool {
    media_type(path).is_some()
}

/// The stdin line for `claude -p --input-format stream-json`: one user message with each
/// image followed by the prompt text. Images that cannot be read, are too large or are not
/// a supported type are left out, and the text says so. Reads files: call off the UI thread.
pub fn claude_message(prompt: &str, images: &[PathBuf]) -> String {
    let mut content = Vec::new();
    let mut skipped = Vec::new();
    for path in images {
        match inline_image(path) {
            Ok(block) => content.push(block),
            Err(why) => skipped.push(format!("{} ({why})", path.display())),
        }
    }
    let mut text = prompt.to_string();
    if !skipped.is_empty() {
        text.push_str("\n\n(These images could not be attached: ");
        text.push_str(&skipped.join("; "));
        text.push(')');
    }
    content.push(json!({ "type": "text", "text": text }));
    let msg = json!({
        "type": "user",
        "message": { "role": "user", "content": content },
    });
    format!("{msg}\n")
}

fn inline_image(path: &Path) -> Result<serde_json::Value, &'static str> {
    let media = media_type(path).ok_or("not a PNG, JPEG, GIF or WebP image")?;
    let size = std::fs::metadata(path).map_err(|_| "cannot be read")?.len();
    if size > MAX_IMAGE_BYTES {
        return Err("too large");
    }
    let bytes = std::fs::read(path).map_err(|_| "cannot be read")?;
    Ok(json!({
        "type": "image",
        "source": {
            "type": "base64",
            "media_type": media,
            "data": base64::engine::general_purpose::STANDARD.encode(bytes),
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_supported_types() {
        assert_eq!(media_type(Path::new("a/B.PNG")), Some("image/png"));
        assert_eq!(media_type(Path::new("x.jpeg")), Some("image/jpeg"));
        assert!(!is_image(Path::new("x.svg")));
        assert!(!is_image(Path::new("png")));
    }

    #[test]
    fn builds_one_user_message_with_images_first() {
        let dir = std::env::temp_dir().join(format!("agents-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        std::fs::write(&png, b"\x89PNG fake").unwrap();
        let line = claude_message("what is this?", &[png, dir.join("missing.png")]);
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(v["type"], "user");
        let content = v["message"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["source"]["media_type"], "image/png");
        assert_eq!(content[0]["source"]["data"], "iVBORyBmYWtl");
        let text = content[1]["text"].as_str().unwrap();
        assert!(text.starts_with("what is this?"));
        assert!(text.contains("missing.png (cannot be read)"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
