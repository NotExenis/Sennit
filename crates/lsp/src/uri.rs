//! `file://` URIs for local paths, as language servers use them.
use std::path::{Path, PathBuf};

fn keep(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/')
}

/// The `file://` URI text for an absolute path. On Windows `C:\a b` becomes
/// `file:///C:/a%20b` (the drive colon stays as it is, as VS Code writes it).
pub fn path_to_uri_string(path: &Path) -> String {
    let mut p = path.to_string_lossy().replace('\\', "/");
    if !p.starts_with('/') {
        p.insert(0, '/');
    }
    let mut out = String::from("file://");
    for (i, b) in p.bytes().enumerate() {
        // `/C:` on Windows paths.
        if keep(b) || (b == b':' && i == 2) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The URI for a path, as `lsp_types` wants it.
pub fn path_to_uri(path: &Path) -> Option<lsp_types::Uri> {
    path_to_uri_string(path).parse().ok()
}

/// The local path of a `file://` URI; `None` for any other scheme or a bad encoding.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // A host part (`file://server/share`) is not a local path.
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let s = String::from_utf8(out).ok()?;
    // `/C:/x` is `C:/x` on Windows.
    let windows_drive =
        s.len() > 2 && s.as_bytes()[2] == b':' && s.as_bytes()[1].is_ascii_alphabetic();
    if cfg!(windows) && windows_drive {
        return Some(PathBuf::from(&s[1..]));
    }
    Some(PathBuf::from(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_paths() {
        let p = Path::new("/home/me/my file #1/ä.rs");
        let u = path_to_uri_string(p);
        assert_eq!(u, "file:///home/me/my%20file%20%231/%C3%A4.rs");
        assert_eq!(uri_to_path(&u).unwrap(), p);
        assert!(path_to_uri(p).is_some());
    }

    #[test]
    fn windows_style_paths_keep_the_drive_colon() {
        assert_eq!(
            path_to_uri_string(Path::new("C:\\a b\\x.rs")),
            "file:///C:/a%20b/x.rs"
        );
    }

    #[test]
    fn rejects_other_uris() {
        assert!(uri_to_path("https://example.com/a").is_none());
        assert!(uri_to_path("file://server/share/a").is_none());
        assert!(uri_to_path("file:///bad%zz").is_none());
        assert_eq!(uri_to_path("file://localhost/a").unwrap(), Path::new("/a"));
    }
}
