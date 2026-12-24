//! One keyboard shortcut that reaches the app from any program. On Wayland the desktop asks the
//! user about it and lets them pick other keys; elsewhere it is always `KEYS`.
use crate::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The shortcut asked for, as shown to the user.
pub const KEYS: &str = if cfg!(target_os = "macos") {
    "Control+Option+Space"
} else {
    "Ctrl+Alt+Space"
};

pub enum HotkeyEvent {
    /// It works now, with these keys.
    Ready(String),
    /// It will not work, and why.
    Failed(String),
    Pressed,
    /// Let go again.
    Released,
}

/// Dropping it gives the shortcut back.
pub struct Hotkey {
    alive: Arc<AtomicBool>,
    _own: Option<everywhere::Registered>,
}

impl Hotkey {
    /// Asks for the shortcut. Call it on the main thread; `tell` is called on another one.
    pub fn start(tell: impl Fn(HotkeyEvent) + Send + 'static) -> Self {
        let alive = Arc::new(AtomicBool::new(true));
        #[cfg(target_os = "linux")]
        if crate::on_wayland() {
            let going = alive.clone();
            std::thread::spawn(move || crate::linux::shortcut::listen(&going, &tell));
            return Self { alive, _own: None };
        }
        let own = match everywhere::Registered::new() {
            Ok(own) => {
                tell(HotkeyEvent::Ready(KEYS.into()));
                let going = alive.clone();
                std::thread::spawn(move || {
                    while going.load(Ordering::Relaxed) {
                        if let Some(event) = everywhere::next(Duration::from_millis(500)) {
                            tell(event);
                        }
                    }
                });
                Some(own)
            }
            Err(e) => {
                tell(HotkeyEvent::Failed(e));
                None
            }
        };
        Self { alive, _own: own }
    }
}

impl Drop for Hotkey {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

/// macOS, Windows and X11.
mod everywhere {
    use super::*;
    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

    pub struct Registered(GlobalHotKeyManager, HotKey);

    impl Registered {
        pub fn new() -> Result<Self> {
            let failed = |e| format!("{KEYS} is not available: {e}");
            let manager = GlobalHotKeyManager::new().map_err(failed)?;
            let keys = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space);
            manager.register(keys).map_err(failed)?;
            Ok(Self(manager, keys))
        }
    }

    impl Drop for Registered {
        fn drop(&mut self) {
            let _ = self.0.unregister(self.1);
        }
    }

    /// Waits at most `time` for something to happen.
    pub fn next(time: Duration) -> Option<HotkeyEvent> {
        let event = GlobalHotKeyEvent::receiver().recv_timeout(time).ok()?;
        Some(match event.state {
            HotKeyState::Pressed => HotkeyEvent::Pressed,
            HotKeyState::Released => HotkeyEvent::Released,
        })
    }
}
