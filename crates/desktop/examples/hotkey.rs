//! Prints when the shortcut is pressed, for some seconds: `cargo run --example hotkey 20`.
use desktop::hotkey::{Hotkey, HotkeyEvent};

fn main() {
    let seconds = std::env::args().nth(1).and_then(|s| s.parse().ok());
    let _hotkey = Hotkey::start(|event| match event {
        HotkeyEvent::Ready(keys) => println!("ready: {keys}"),
        HotkeyEvent::Failed(why) => println!("failed: {why}"),
        HotkeyEvent::Pressed => println!("pressed"),
        HotkeyEvent::Released => println!("released"),
    });
    std::thread::sleep(std::time::Duration::from_secs(seconds.unwrap_or(20)));
}
