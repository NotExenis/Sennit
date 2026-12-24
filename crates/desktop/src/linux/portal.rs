//! Wayland: the desktop's own remote control session (xdg-desktop-portal). The system asks the
//! user which screens may be seen and controlled, and can remember the answer.
use super::outputs;
use crate::keys::{keysym, Key};
use crate::{Button, Desktop, Result};
use ashpd::desktop::remote_desktop::{
    Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions,
};
use ashpd::desktop::screencast::{Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::screenshot::Screenshot;
use ashpd::desktop::{PersistMode, Session};
use ashpd::zbus;
use futures_lite::future::block_on;
use image::{imageops, RgbImage};
use std::path::{Path, PathBuf};

/// A screen the user shared: the portal's id for it, and its place on the desktop.
#[derive(Debug, Clone, Copy)]
struct Screen {
    stream: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

pub struct Portal {
    bus: zbus::Connection,
    remote: RemoteDesktop,
    session: Session<RemoteDesktop>,
    screens: Vec<Screen>,
}

fn failed(e: ashpd::Error) -> String {
    format!("the desktop refused: {e}")
}

fn state(down: bool) -> KeyState {
    if down {
        KeyState::Pressed
    } else {
        KeyState::Released
    }
}

impl Portal {
    pub fn open(state_dir: &Path) -> Result<Self> {
        block_on(Self::connect(state_dir.join("wayland-permission")))
    }

    async fn connect(token_file: PathBuf) -> Result<Self> {
        let unavailable =
            |e| format!("this desktop has no remote control permission (xdg-desktop-portal): {e}");
        let bus = super::bus().await.map_err(|e| unavailable(e.into()))?;
        let remote = RemoteDesktop::with_connection(bus.clone())
            .await
            .map_err(unavailable)?;
        let cast = Screencast::with_connection(bus.clone())
            .await
            .map_err(unavailable)?;
        let session = remote
            .create_session(Default::default())
            .await
            .map_err(unavailable)?;
        let token = std::fs::read_to_string(&token_file).ok();
        remote
            .select_devices(
                &session,
                SelectDevicesOptions::default()
                    .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)
                    .set_persist_mode(PersistMode::ExplicitlyRevoked)
                    .set_restore_token(token.as_deref()),
            )
            .await
            .map_err(unavailable)?;
        cast.select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_sources(SourceType::MONITOR)
                .set_multiple(true),
        )
        .await
        .map_err(unavailable)?;
        let granted = remote
            .start(&session, None, Default::default())
            .await
            .and_then(|r| r.response())
            .map_err(|e| format!("the user did not allow controlling the screen ({e})"))?;
        // A token works once; each start gives the next one.
        match granted.restore_token() {
            Some(t) => save_private(&token_file, t),
            None => drop(std::fs::remove_file(&token_file)),
        }
        if !granted
            .devices()
            .contains(DeviceType::KEYBOARD | DeviceType::POINTER)
        {
            return Err("the user did not allow the mouse and keyboard".into());
        }
        let mut screens: Vec<Screen> = granted
            .streams()
            .iter()
            .filter_map(|s| {
                let (x, y) = s.position().unwrap_or_default();
                let (width, height) = s.size()?;
                (width > 0 && height > 0).then_some(Screen {
                    stream: s.pipe_wire_node_id(),
                    x,
                    y,
                    width,
                    height,
                })
            })
            .collect();
        screens.sort_by_key(|s| (s.x, s.y));
        if screens.is_empty() {
            return Err("the user shared no screen".into());
        }
        Ok(Self {
            bus,
            remote,
            session,
            screens,
        })
    }

    fn screen(&self, i: usize) -> Result<Screen> {
        let screen = self.screens.get(i).copied();
        screen.ok_or_else(|| "there is no such screen".into())
    }

    fn keysym(&self, sym: i32, down: bool) -> Result<()> {
        block_on(self.remote.notify_keyboard_keysym(
            &self.session,
            sym,
            state(down),
            Default::default(),
        ))
        .map_err(failed)
    }
}

impl Desktop for Portal {
    fn screen_count(&mut self) -> Result<usize> {
        Ok(self.screens.len())
    }

    fn capture(&mut self, screen: usize) -> Result<RgbImage> {
        let screen = self.screen(screen)?;
        let picture = take_picture(&self.bus)?;
        let shared = self
            .screens
            .iter()
            .map(|s| (s.x, s.y, s.x + s.width, s.y + s.height))
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)));
        let bounds = outputs::desktop_bounds()
            .or(shared)
            .ok_or("no screen is shared")?;
        let (x, y, w, h) = part_of(picture.dimensions(), bounds, screen)
            .ok_or("the screens changed; stop and start the task again")?;
        Ok(imageops::crop_imm(&picture, x, y, w, h).to_image())
    }

    fn move_to(&mut self, screen: usize, x: f64, y: f64) -> Result<()> {
        let s = self.screen(screen)?;
        let at = |size: i32, f: f64| (f64::from(size) * f).min(f64::from(size) - 1.0);
        block_on(self.remote.notify_pointer_motion_absolute(
            &self.session,
            s.stream,
            at(s.width, x),
            at(s.height, y),
            Default::default(),
        ))
        .map_err(failed)
    }

    fn button(&mut self, button: Button, down: bool) -> Result<()> {
        // Linux input event codes.
        let code = match button {
            Button::Left => 0x110,
            Button::Right => 0x111,
            Button::Middle => 0x112,
        };
        block_on(self.remote.notify_pointer_button(
            &self.session,
            code,
            state(down),
            Default::default(),
        ))
        .map_err(failed)
    }

    fn scroll(&mut self, right: i32, down: i32) -> Result<()> {
        for (steps, axis) in [(right, Axis::Horizontal), (down, Axis::Vertical)] {
            if steps != 0 {
                block_on(self.remote.notify_pointer_axis_discrete(
                    &self.session,
                    axis,
                    steps,
                    Default::default(),
                ))
                .map_err(failed)?;
            }
        }
        Ok(())
    }

    fn key(&mut self, key: Key, down: bool) -> Result<()> {
        self.keysym(keysym(key), down)
    }

    fn place(&mut self, screen: usize) -> Option<[i32; 4]> {
        let s = self.screens.get(screen)?;
        Some([s.x, s.y, s.width, s.height])
    }

    fn type_char(&mut self, c: char) -> Result<()> {
        let sym = keysym(Key::Char(c));
        self.keysym(sym, true)?;
        self.keysym(sym, false)
    }
}

/// A picture of the whole desktop.
fn take_picture(bus: &zbus::Connection) -> Result<RgbImage> {
    let mut tries = 0;
    loop {
        let shot = block_on(async {
            Screenshot::request()
                .connection(Some(bus.clone()))
                .interactive(false)
                .modal(false)
                .send()
                .await?
                .response()
        })
        .map_err(|e| format!("the desktop gave no screenshot: {e}"))?;
        let path = file_path(shot.uri().as_str()).ok_or("the screenshot is not a file")?;
        let bytes = std::fs::read(&path);
        // It is a copy made for us, in the user's pictures folder on some desktops.
        let _ = std::fs::remove_file(&path);
        // KDE names them by the second: another chat's may have had the same name.
        match bytes
            .map_err(|e| e.to_string())
            .and_then(|b| image::load_from_memory(&b).map_err(|e| e.to_string()))
        {
            Ok(picture) => return Ok(picture.into_rgb8()),
            Err(e) if tries == 3 => return Err(format!("could not read the screenshot: {e}")),
            Err(_) => tries += 1,
        }
        std::thread::sleep(std::time::Duration::from_millis(350));
    }
}

/// Where `screen` is on a picture of the whole desktop.
fn part_of(
    picture: (u32, u32),
    bounds: (i32, i32, i32, i32),
    screen: Screen,
) -> Option<(u32, u32, u32, u32)> {
    let (width, height) = (bounds.2 - bounds.0, bounds.3 - bounds.1);
    if width <= 0 || height <= 0 {
        return None;
    }
    // The picture has more pixels than the desktop has units on scaled displays.
    let sx = f64::from(picture.0) / f64::from(width);
    let sy = f64::from(picture.1) / f64::from(height);
    if (sx / sy - 1.0).abs() > 0.02 {
        return None;
    }
    let at = |v: i32, scale: f64| (f64::from(v) * scale).round().max(0.0) as u32;
    let (x, y) = (at(screen.x - bounds.0, sx), at(screen.y - bounds.1, sy));
    let w = at(screen.width, sx).min(picture.0.checked_sub(x)?);
    let h = at(screen.height, sy).min(picture.1.checked_sub(y)?);
    (w > 0 && h > 0).then_some((x, y, w, h))
}

/// The path in a `file://` address.
fn file_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let path = uri.strip_prefix("file://")?;
    let path = &path[path.find('/')?..];
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.bytes();
    while let Some(b) = rest.next() {
        if b == b'%' {
            let hex = [rest.next()?, rest.next()?];
            bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            bytes.push(b);
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

/// Writes a file only the user can read. Without it the system just asks again next time.
fn save_private(path: &Path, text: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = written {
        eprintln!("could not remember the screen permission: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_screen_on_the_picture() {
        let screen = |x, y, width, height| Screen {
            stream: 1,
            x,
            y,
            width,
            height,
        };
        let two = (0, 0, 5120, 1440);
        let right = screen(2560, 0, 2560, 1440);
        assert_eq!(
            part_of((5120, 1440), two, right),
            Some((2560, 0, 2560, 1440))
        );
        // Scaled 1.5 times, and a desktop that starts left of zero.
        assert_eq!(
            part_of(
                (3000, 1500),
                (-1000, 0, 1000, 1000),
                screen(0, 0, 1000, 1000)
            ),
            Some((1500, 0, 1500, 1500))
        );
        // The picture does not fit what is known of the desktop.
        assert_eq!(part_of((2560, 1440), two, right), None);
        assert_eq!(part_of((10, 10), (0, 0, 0, 0), right), None);
    }

    #[test]
    fn reads_file_addresses() {
        let path = |u| file_path(u).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(path("file:///tmp/a%20b.png").unwrap(), "/tmp/a b.png");
        assert_eq!(path("file://host/x.png").unwrap(), "/x.png");
        assert_eq!(path("https://x/y"), None);
        assert_eq!(path("file:///a%2"), None);
    }
}
