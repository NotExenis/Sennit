//! The shortcut on Wayland: the desktop's own GlobalShortcuts permission (xdg-desktop-portal).
use crate::hotkey::HotkeyEvent;
use crate::Result;
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_lite::future::{block_on, or};
use futures_lite::StreamExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const ID: &str = "talk";

pub fn listen(alive: &AtomicBool, tell: &dyn Fn(HotkeyEvent)) {
    if let Err(e) = block_on(run(alive, tell)) {
        tell(HotkeyEvent::Failed(e));
    }
}

async fn run(alive: &AtomicBool, tell: &dyn Fn(HotkeyEvent)) -> Result<()> {
    let unavailable = |e: ashpd::Error| format!("this desktop gives no shortcut to apps: {e}");
    let bus = super::bus().await.map_err(|e| unavailable(e.into()))?;
    let portal = GlobalShortcuts::with_connection(bus)
        .await
        .map_err(unavailable)?;
    let session = portal
        .create_session(Default::default())
        .await
        .map_err(unavailable)?;
    let wanted = NewShortcut::new(ID, "Talk to the assistant, or stop it")
        .preferred_trigger("CTRL+ALT+space");
    let bound = portal
        .bind_shortcuts(&session, &[wanted], None, Default::default())
        .await
        .and_then(|r| r.response())
        .map_err(unavailable)?;
    let mut presses = portal.receive_activated().await.map_err(unavailable)?;
    let mut releases = portal.receive_deactivated().await.map_err(unavailable)?;
    let keys = bound.shortcuts().iter().find(|s| s.id() == ID);
    match keys.map(|s| s.trigger_description().trim()) {
        Some(keys) if !keys.is_empty() => tell(HotkeyEvent::Ready(keys.into())),
        _ => tell(HotkeyEvent::Failed(
            "no shortcut was chosen; you can set one in the system's shortcut settings".into(),
        )),
    }
    while alive.load(Ordering::Relaxed) {
        let press = async {
            let id = presses.next().await?.shortcut_id().to_string();
            Some((id, HotkeyEvent::Pressed))
        };
        let release = async {
            let id = releases.next().await?.shortcut_id().to_string();
            Some((id, HotkeyEvent::Released))
        };
        let pause = async {
            async_io::Timer::after(Duration::from_millis(500)).await;
            None
        };
        if let Some((id, event)) = or(or(press, release), pause).await {
            if id == ID {
                tell(event);
            }
        }
    }
    let _ = session.close().await;
    Ok(())
}
