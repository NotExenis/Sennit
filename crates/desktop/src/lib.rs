//! Screen control for the agent: sees the screens and uses the mouse and keyboard.
//!
//! The app starts itself again as a small MCP server (`run_server`) for the CLI to talk to, only
//! for chats where the user switched this on. It ends with the CLI: closing its input stops
//! whatever it is doing. Nothing here talks to the network.
mod apps;
pub mod hotkey;
mod keys;
mod launch;
#[cfg(target_os = "linux")]
mod linux;
mod native;
mod picture;
mod server;

pub use server::run_server;

use image::RgbImage;
use keys::Key;
use std::path::Path;

type Result<T> = std::result::Result<T, String>;

/// The name of the MCP server; Claude calls its tools `mcp__<name>__<tool>`.
pub const SERVER_NAME: &str = "sennit-computer";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Button {
    Left,
    Middle,
    Right,
}

/// One way of controlling a desktop. Screens are numbered from 0; positions are fractions of a
/// screen (0 to 1), so no caller has to know about display scaling.
trait Desktop {
    fn screen_count(&mut self) -> Result<usize>;
    fn capture(&mut self, screen: usize) -> Result<RgbImage>;
    fn move_to(&mut self, screen: usize, x: f64, y: f64) -> Result<()>;
    fn button(&mut self, button: Button, down: bool) -> Result<()>;
    /// Wheel steps, right and down.
    fn scroll(&mut self, right: i32, down: i32) -> Result<()>;
    fn key(&mut self, key: Key, down: bool) -> Result<()>;
    fn type_char(&mut self, c: char) -> Result<()>;
    /// Where the pointer is, if the system tells (Wayland does not).
    fn pointer(&mut self) -> Option<(i32, i32)> {
        None
    }
    /// Left, top, width and height of a screen on the desktop.
    fn place(&mut self, screen: usize) -> Option<[i32; 4]>;
}

#[cfg(target_os = "linux")]
fn on_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

/// Connects to the desktop. May show the system's permission dialog and wait for the answer.
/// `state_dir` keeps the permission the user chose to have remembered.
fn open(state_dir: &Path) -> Result<Box<dyn Desktop>> {
    #[cfg(target_os = "linux")]
    if on_wayland() {
        return Ok(Box::new(linux::portal::Portal::open(state_dir)?));
    }
    #[cfg(not(target_os = "linux"))]
    let _ = state_dir;
    Ok(Box::new(native::Native::open()?))
}
