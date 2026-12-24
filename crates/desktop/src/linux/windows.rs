//! Where windows are. On Wayland only the desktop itself knows; KDE tells it to scripts that are
//! loaded over D-Bus. Other desktops have no such way, and are done without.
use super::Bus;
use crate::apps::plain;
use crate::Result;
use ashpd::zbus;
use futures_lite::future::{block_on, or};
use futures_lite::StreamExt;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

/// A window as the desktop knows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub title: String,
    pub program: String,
    pub pid: u32,
    pub active: bool,
    /// Not a panel, a menu or a notification.
    pub normal: bool,
    /// Left, top, width and height of what the program draws, on the desktop.
    pub place: [i32; 4],
}

const KWIN: &str = "org.kde.KWin";
const KWIN_SCRIPTING: &str = "org.kde.kwin.Scripting";
const NAME: &str = "sennit-windows";
const TELL: &str = "dev.sennit.Windows";

/// Sends the windows, the topmost first, to whoever asked. WANTED is the plain name of a window
/// to bring to the front first, or empty. KEYBOARD: whether the topmost window gets the keyboard
/// when none has it.
const SCRIPT: &str = r#"
const wanted = WANTED;
const keyboard = KEYBOARD;
const isWord = c => c.toLowerCase() !== c.toUpperCase() || (c >= "0" && c <= "9");
const plain = t => Array.from(String(t).toLowerCase()).filter(isWord).join("");
// What floats on top and is in neither the task bar nor the switcher, like the assistant's own bubble,
// is not where the user works, though the desktop calls it normal.
const isNormal = w => w.normalWindow && !(w.skipTaskbar && w.skipSwitcher);
const all = workspace.stackingOrder.slice().reverse();
let raised = false;
if (wanted) {
    const it = all.find(w => isNormal(w) && (plain(w.caption).includes(wanted) || plain(w.resourceClass).includes(wanted)));
    if (it) { it.minimized = false; workspace.activeWindow = it; raised = true; }
}
const here = w => !w.minimized && !w.hidden && w.managed !== false
    && (w.onAllDesktops || w.desktops.some(d => d.id === workspace.currentDesktop.id));
if (keyboard && !(workspace.activeWindow && isNormal(workspace.activeWindow))) {
    const it = all.find(w => isNormal(w) && here(w));
    if (it) { workspace.activeWindow = it; }
}
const list = all.filter(here).slice(0, 60).map(w => ({
    title: w.caption, program: String(w.resourceClass), pid: w.pid, active: w.active, normal: isNormal(w),
    place: [w.clientGeometry.x, w.clientGeometry.y, w.clientGeometry.width, w.clientGeometry.height],
}));
callDBus(ASKER, "/windows", "dev.sennit.Windows", "Tell", JSON.stringify({ raised, list }));
"#;

/// The windows on the current desktop.
pub fn list(session: &Bus, script: &Path) -> Result<Vec<Placed>> {
    let told = run(session, script, "", false)?;
    let list = told["list"].as_array().into_iter().flatten();
    Ok(list.filter_map(read).collect())
}

/// Brings the window called `name` to the front.
pub fn raise(session: &Bus, script: &Path, name: &str) -> Result<bool> {
    Ok(run(session, script, &plain(name), false)?["raised"] == true)
}

/// Gives the keyboard to the topmost window, if the assistant's bubble has it.
pub fn take_keyboard(session: &Bus, script: &Path) -> Result<()> {
    run(session, script, "", true).map(drop)
}

fn read(w: &Value) -> Option<Placed> {
    let n = |i: usize| w["place"][i].as_f64().map(|v| v.round() as i32);
    Some(Placed {
        title: w["title"].as_str()?.to_string(),
        program: w["program"].as_str().unwrap_or_default().to_string(),
        pid: w["pid"].as_u64()? as u32,
        active: w["active"] == true,
        normal: w["normal"] == true,
        place: [n(0)?, n(1)?, n(2)?, n(3)?],
    })
}

fn run(session: &Bus, file: &Path, wanted: &str, keyboard: bool) -> Result<Value> {
    let failed = |e: zbus::Error| format!("the desktop tells no windows: {e}");
    let asker = session
        .0
        .unique_name()
        .ok_or("no name on the bus")?
        .as_str();
    let quoted = |s: &str| Value::from(s).to_string();
    let text = SCRIPT
        .replace("KEYBOARD", if keyboard { "true" } else { "false" })
        .replace("WANTED", &quoted(wanted))
        .replace("ASKER", &quoted(asker));
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(file, text).map_err(|e| format!("could not ask for the windows: {e}"))?;
    let file = file.to_string_lossy();

    const SCRIPTING: (&str, &str) = (KWIN, "/Scripting");
    let unload = || {
        let _ = session.ask::<_, bool>(SCRIPTING, KWIN_SCRIPTING, "unloadScript", &(NAME,));
    };
    let mut messages = zbus::MessageStream::from(&session.0);
    // One a crash left behind would keep this one from loading.
    unload();
    let id: i32 = session
        .ask(SCRIPTING, KWIN_SCRIPTING, "loadScript", &(&*file, NAME))
        .map_err(failed)?;
    let path = format!("/Scripting/Script{id}");
    session
        .ask::<_, ()>((KWIN, &path), "org.kde.kwin.Script", "run", &())
        .map_err(failed)?;
    let answer = async {
        while let Some(Ok(message)) = messages.next().await {
            let header = message.header();
            if header.interface().is_some_and(|i| i.as_str() == TELL) {
                return message.body().deserialize::<String>().ok();
            }
        }
        None
    };
    let late = async {
        async_io::Timer::after(Duration::from_millis(500)).await;
        None
    };
    let told = block_on(or(answer, late));
    unload();
    let told = told.ok_or("the desktop did not tell its windows")?;
    serde_json::from_str(&told).map_err(|e| format!("the desktop's windows: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_desktop_tells() {
        let w = serde_json::json!({ "title": "A", "program": "a", "pid": 4, "active": true,
            "normal": true, "place": [1.5, 2, 30, 40] });
        let got = read(&w).unwrap();
        assert_eq!((got.pid, got.place), (4, [2, 2, 30, 40]));
        assert!(got.active && got.normal);
        assert!(read(&serde_json::json!({ "title": "A" })).is_none());
    }
}
