//! The app's name in one place. Changing the product name should touch this file (plus the
//! theme file and the packaging), not the code that uses it.
//!
//! The app was called `claude-ide` until 0.1.12. That name only lives on where dropping it
//! would break something for people who already use the app: `OLD_DATA_DIR_NAME` below, the
//! signing namespace in `update.rs`, the skill marker in the `skills` crate, and copies of the
//! release files that 0.1.12 looks for (`release.yml`).

use std::path::PathBuf;

/// Shown in the title bar and the window title.
pub const APP_NAME: &str = "Sennit";

/// Folder name under the user's data directory (chats, accounts, extensions).
const DATA_DIR_NAME: &str = "Sennit";

/// The folder's name before the app was renamed. An install that has one keeps using it: some
/// CLIs tie an account's login to the path of its folder, so moving it would sign them out.
const OLD_DATA_DIR_NAME: &str = "claude-ide";

/// The app's data folder (database, account folders, skills, extensions).
pub fn data_dir() -> Option<PathBuf> {
    // Developer aid: `SENNIT_DATA_DIR=/folder` keeps a test copy away from the real data, also on
    // Windows and macOS, where the system names the folder.
    #[cfg(debug_assertions)] // developer aid: compiled out of release builds
    if let Some(dir) = std::env::var_os("SENNIT_DATA_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let dir =
        |name| directories::ProjectDirs::from("", "", name).map(|d| d.data_dir().to_path_buf());
    Some(pick_data_dir(dir(DATA_DIR_NAME)?, dir(OLD_DATA_DIR_NAME)?))
}

fn pick_data_dir(new: PathBuf, old: PathBuf) -> PathBuf {
    let used = |d: &PathBuf| d.join("app.db").exists();
    if !used(&new) && used(&old) {
        old
    } else {
        new
    }
}

/// Reverse-DNS style id the window system uses to match the window to its desktop entry
/// and icon (the Linux `StartupWMClass`).
pub const APP_ID: &str = "sennit";

/// Who the app is to Windows (its AppUserModelID), which shows no notifications without one. The
/// shortcuts in `packaging/windows/installer.iss` carry the same id: with another one, the window
/// would not join its pinned taskbar button.
pub const WINDOWS_ID: &str = "NotExenis.Sennit";

const LOGO_PNG: &[u8] = include_bytes!("../assets/icon-64.png");

/// The app logo, decoded once.
pub fn logo() -> std::sync::Arc<gpui_kit::Image> {
    static LOGO: std::sync::OnceLock<std::sync::Arc<gpui_kit::Image>> = std::sync::OnceLock::new();
    LOGO.get_or_init(|| {
        std::sync::Arc::new(gpui_kit::Image::from_bytes(
            gpui_kit::ImageFormat::Png,
            LOGO_PNG.to_vec(),
        ))
    })
    .clone()
}

/// The GitHub repository releases are published to (`owner/name`). Update this with the name.
pub const REPO: &str = "NotExenis/Sennit";

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn an_install_from_before_the_rename_keeps_its_folder() {
        let d = std::env::temp_dir().join(format!("sennit-test-brand-{}", std::process::id()));
        let (new, old) = (d.join("new"), d.join("old"));
        for p in [&new, &old] {
            std::fs::create_dir_all(p).unwrap();
        }
        let pick = || pick_data_dir(new.clone(), old.clone());
        assert_eq!(pick(), new, "a first start");
        std::fs::write(old.join("app.db"), "").unwrap();
        assert_eq!(pick(), old);
        std::fs::write(new.join("app.db"), "").unwrap();
        assert_eq!(pick(), new);
        let _ = std::fs::remove_dir_all(&d);
    }
}
