//! Pane programs: separate programs that fill a pane of the window. This crate starts them and
//! speaks their protocol (`docs/PANES.md`); drawing is up to `ui`.
#![cfg_attr(windows, feature(windows_process_extensions_raw_attribute))]
pub mod guard;
pub mod io;
pub mod limits;
pub mod lock;
pub mod manifest;
pub mod messages;
pub mod process;
pub mod saved;
pub mod token;
pub mod tools;

pub use limits::Refused;
pub use lock::Lock;
pub use manifest::{Manifest, ManifestError};
pub use messages::{Format, FromProgram, Mods, PointerKind, TextStyle, Theme, ToProgram, Widget};
pub use process::{end_all, start, Error, Event, Program, Start};
pub use saved::{Saved, Source};
pub use tools::Tools;

/// Turns RGBA pixels into BGRA, which the app draws, or back.
pub fn swap_red_blue(pixels: &mut [u8]) {
    for p in pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
}
