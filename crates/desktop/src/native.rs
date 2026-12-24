//! macOS, Windows and X11: input through `enigo`, screenshots through the system.
use super::{Button, Desktop, Key, Result};
use enigo::{Axis, Direction, Enigo, Keyboard, Mouse, Settings};
use image::RgbImage;

/// A screen: where it is in the coordinates the mouse uses.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

pub struct Native {
    enigo: Enigo,
    screens: system::Screens,
}

fn failed(e: impl std::fmt::Display) -> String {
    format!("the system refused the input: {e}")
}

fn direction(down: bool) -> Direction {
    if down {
        Direction::Press
    } else {
        Direction::Release
    }
}

impl Native {
    pub fn open() -> Result<Self> {
        system::prepare();
        let screens = system::Screens::open()?;
        let enigo = Enigo::new(&Settings::default()).map_err(|e| {
            if cfg!(target_os = "macos") {
                "Sennit may not control this Mac yet. Ask the user to allow it in System Settings > \
                 Privacy & Security > Accessibility (and Screen Recording), then restart Sennit."
                    .to_string()
            } else {
                format!("could not reach the mouse and keyboard: {e}")
            }
        })?;
        Ok(Self { enigo, screens })
    }
}

impl Desktop for Native {
    fn screen_count(&mut self) -> Result<usize> {
        Ok(self.screens.places()?.len())
    }

    fn capture(&mut self, screen: usize) -> Result<RgbImage> {
        self.screens.capture(screen)
    }

    fn move_to(&mut self, screen: usize, x: f64, y: f64) -> Result<()> {
        let places = self.screens.places()?;
        let p = places.get(screen).ok_or("there is no such screen")?;
        let at = |start: i32, size: u32, f: f64| {
            start + ((f64::from(size) * f) as i32).min(size as i32 - 1)
        };
        system::move_mouse(&mut self.enigo, at(p.x, p.width, x), at(p.y, p.height, y))
    }

    fn button(&mut self, button: Button, down: bool) -> Result<()> {
        let b = match button {
            Button::Left => enigo::Button::Left,
            Button::Middle => enigo::Button::Middle,
            Button::Right => enigo::Button::Right,
        };
        self.enigo.button(b, direction(down)).map_err(failed)
    }

    fn scroll(&mut self, right: i32, down: i32) -> Result<()> {
        for (steps, axis) in [(right, Axis::Horizontal), (down, Axis::Vertical)] {
            if steps != 0 {
                self.enigo.scroll(steps, axis).map_err(failed)?;
            }
        }
        Ok(())
    }

    fn key(&mut self, key: Key, down: bool) -> Result<()> {
        self.enigo
            .key(enigo_key(key), direction(down))
            .map_err(failed)
    }

    fn type_char(&mut self, c: char) -> Result<()> {
        match c {
            '\n' => self.enigo.key(enigo::Key::Return, Direction::Click),
            '\t' => self.enigo.key(enigo::Key::Tab, Direction::Click),
            c => self.enigo.text(c.encode_utf8(&mut [0; 4])),
        }
        .map_err(failed)
    }

    fn pointer(&mut self) -> Option<(i32, i32)> {
        self.enigo.location().ok()
    }

    fn place(&mut self, screen: usize) -> Option<[i32; 4]> {
        let p = *self.screens.places().ok()?.get(screen)?;
        Some([p.x, p.y, p.width as i32, p.height as i32])
    }
}

fn enigo_key(key: Key) -> enigo::Key {
    use enigo::Key as E;
    match key {
        Key::Char(c) => E::Unicode(c),
        Key::Ctrl => E::Control,
        Key::Alt => E::Alt,
        Key::Shift => E::Shift,
        Key::Super => E::Meta,
        Key::Enter => E::Return,
        Key::Tab => E::Tab,
        Key::Escape => E::Escape,
        Key::Backspace => E::Backspace,
        Key::Delete => E::Delete,
        #[cfg(not(target_os = "macos"))]
        Key::Insert => E::Insert,
        // Mac keyboards have Help in its place.
        #[cfg(target_os = "macos")]
        Key::Insert => E::Help,
        Key::Home => E::Home,
        Key::End => E::End,
        Key::PageUp => E::PageUp,
        Key::PageDown => E::PageDown,
        Key::Up => E::UpArrow,
        Key::Down => E::DownArrow,
        Key::Left => E::LeftArrow,
        Key::Right => E::RightArrow,
        Key::F(n) => match n {
            1 => E::F1,
            2 => E::F2,
            3 => E::F3,
            4 => E::F4,
            5 => E::F5,
            6 => E::F6,
            7 => E::F7,
            8 => E::F8,
            9 => E::F9,
            10 => E::F10,
            11 => E::F11,
            _ => E::F12,
        },
    }
}

#[cfg(target_os = "linux")]
use crate::linux::x11 as system;

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod system {
    use super::{Place, Result};
    use enigo::Enigo;
    use image::RgbImage;
    use xcap::Monitor;

    /// Windows: count in real pixels, or everything is off on a scaled display.
    pub fn prepare() {
        #[cfg(target_os = "windows")]
        // SAFETY: takes a constant, touches no memory of ours.
        unsafe {
            use windows_sys::Win32::UI::HiDpi::*;
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }

    pub struct Screens;

    impl Screens {
        pub fn open() -> Result<Self> {
            Ok(Self)
        }

        /// Looked up each time: monitors come and go. The main one is first.
        fn monitors() -> Result<Vec<(Monitor, Place)>> {
            let mut list = Vec::new();
            for m in Monitor::all().map_err(failed)? {
                let place = Place {
                    x: m.x().map_err(failed)?,
                    y: m.y().map_err(failed)?,
                    width: m.width().map_err(failed)?,
                    height: m.height().map_err(failed)?,
                };
                list.push((m, place));
            }
            list.sort_by_key(|(m, p)| (!m.is_primary().unwrap_or(false), p.x, p.y));
            Ok(list)
        }

        pub fn places(&self) -> Result<Vec<Place>> {
            Ok(Self::monitors()?.into_iter().map(|(_, p)| p).collect())
        }

        pub fn capture(&self, screen: usize) -> Result<RgbImage> {
            let list = Self::monitors()?;
            let (monitor, _) = list.get(screen).ok_or("there is no such screen")?;
            let picture = monitor.capture_image().map_err(failed)?;
            Ok(image::DynamicImage::ImageRgba8(picture).into_rgb8())
        }
    }

    fn failed(e: impl std::fmt::Display) -> String {
        if cfg!(target_os = "macos") {
            format!(
                "could not take a screenshot ({e}). Ask the user to allow Sennit in System Settings \
                 > Privacy & Security > Screen Recording, then restart Sennit."
            )
        } else {
            format!("could not take a screenshot: {e}")
        }
    }

    #[cfg(target_os = "macos")]
    pub fn move_mouse(enigo: &mut Enigo, x: i32, y: i32) -> Result<()> {
        use enigo::Mouse;
        enigo
            .move_mouse(x, y, enigo::Coordinate::Abs)
            .map_err(super::failed)
    }

    /// `enigo` only knows the main screen here.
    #[cfg(target_os = "windows")]
    pub fn move_mouse(_: &mut Enigo, x: i32, y: i32) -> Result<()> {
        // SAFETY: takes two numbers, touches no memory of ours.
        let ok = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos(x, y) };
        if ok == 0 {
            return Err(super::failed(std::io::Error::last_os_error()));
        }
        Ok(())
    }
}
