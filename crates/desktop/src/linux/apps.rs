//! Linux: the accessibility bus (AT-SPI), which most toolkits speak, and KDE's window list, which
//! knows where windows are (programs on Wayland do not).
use super::windows::{self, Placed};
use super::Bus;
use crate::apps::{is_called, one_line, Apps, Look, Thing, Window};
use crate::Result;
use ashpd::zbus;
use futures_lite::future::block_on;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use zbus::{connection::Builder, OwnedObjectPath, OwnedVariant, Variant};

const REGISTRY: &str = "org.a11y.atspi.Registry";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const A11Y: (&str, &str) = ("org.a11y.Bus", "/org/a11y/bus");
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
const ACTION: &str = "org.a11y.atspi.Action";
const TEXT: &str = "org.a11y.atspi.Text";
const EDITABLE: &str = "org.a11y.atspi.EditableText";

/// A program that is stuck must not hold up the rest.
const ANSWER: Duration = Duration::from_millis(400);
/// Looking into a window takes no longer than this; web pages can have thousands of parts.
const LOOK: Duration = Duration::from_millis(450);
/// Programs need a moment to start telling about themselves the first time they are asked to.
const WAKE: Duration = Duration::from_millis(900);
/// Toolkits show a press before they act on it, and drop another one meanwhile.
const PRESSED: Duration = Duration::from_millis(120);
const MOST: usize = 160;

const ACTIVE: u32 = 1;
const CHECKED: u32 = 4;
const EDITABLE_STATE: u32 = 7;
const EXPANDED: u32 = 10;
const FOCUSED: u32 = 12;
const SELECTED: u32 = 23;
const SENSITIVE: u32 = 24;
const SHOWING: u32 = 25;
const PASSWORD: u32 = 40;
/// The role of a web page.
const PAGE: u32 = 95;

/// Actions that do what a click does, in the order they are preferred. Toolkits have a name each.
const PRESSES: [&str; 8] = [
    "click",
    "press",
    "activate",
    "toggle",
    "jump",
    "open",
    "showmenu",
    "dodefault",
];

/// One part of a program.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Part {
    bus: String,
    path: String,
}

type Ref = (String, OwnedObjectPath);

pub struct Atspi {
    bus: Bus,
    session: Bus,
    /// It was off, so it is turned off again at the end.
    turned_on: bool,
    /// Programs may still have to start telling.
    fresh: bool,
    script: PathBuf,
    /// Something in the last look was still being made: an empty page, or a button without a place.
    unfinished: bool,
    /// The parts of the last look, and whether each is a password field.
    parts: Vec<(Part, bool)>,
}

fn failed(e: impl std::fmt::Display) -> String {
    format!("accessibility: {e}")
}

/// What a kind of part is called, for those that can be used.
fn kind(role: u32, editable: bool) -> Option<&'static str> {
    Some(match role {
        7 => "checkbox",
        8 | 35 | 45 => "menu item",
        11 => "dropdown",
        26 => "icon",
        32 => "list item",
        33 => "menu",
        37 => "tab",
        PASSWORD => "password field",
        43 => "button",
        44 => "option",
        51 => "slider",
        52 => "number field",
        56 => "cell",
        62 => "toggle",
        79 => "text field",
        88 => "link",
        91 => "tree item",
        _ if editable => "text field",
        _ => return None,
    })
}

fn has(states: &[u32], bit: u32) -> bool {
    let word = states.get(bit as usize / 32).copied().unwrap_or(0);
    word & (1 << (bit % 32)) != 0
}

impl Atspi {
    pub fn open(state_dir: &Path) -> Result<Self> {
        let session = Bus::session().map_err(failed)?;
        let on = session
            .ask::<_, OwnedVariant>(A11Y, PROPERTIES, "Get", &("org.a11y.Status", "IsEnabled"))
            .ok()
            .and_then(|v| bool::try_from(v).ok());
        let address: String = session
            .ask(A11Y, "org.a11y.Bus", "GetAddress", &())
            .map_err(failed)?;
        let bus = Builder::address(address.as_str())
            .method_timeout(ANSWER)
            .build();
        let bus = Bus(block_on(bus).map_err(failed)?);
        let this = Self {
            bus,
            session,
            turned_on: on == Some(false),
            fresh: on != Some(true),
            script: state_dir.join("windows.js"),
            unfinished: false,
            parts: Vec::new(),
        };
        if this.turned_on {
            this.tell_programs(true);
        }
        Ok(this)
    }

    /// Programs only tell about themselves while the desktop says that someone listens.
    fn tell_programs(&self, on: bool) {
        let status = ("org.a11y.Status", "IsEnabled", Variant::from(on));
        let _ = self.session.ask::<_, ()>(A11Y, PROPERTIES, "Set", &status);
    }

    fn call<B, R>(&self, part: &Part, interface: &str, method: &str, body: &B) -> Option<R>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: serde::de::DeserializeOwned + zbus::zvariant::Type,
    {
        self.bus
            .ask((&part.bus, &part.path), interface, method, body)
            .ok()
    }

    fn property<T: TryFrom<OwnedVariant>>(
        &self,
        part: &Part,
        interface: &str,
        name: &str,
    ) -> Option<T> {
        let v: OwnedVariant = self.call(part, PROPERTIES, "Get", &(interface, name))?;
        T::try_from(v).ok()
    }

    fn name(&self, part: &Part) -> String {
        self.property(part, ACCESSIBLE, "Name").unwrap_or_default()
    }

    fn children(&self, part: &Part) -> Vec<Part> {
        let refs: Vec<Ref> = self
            .call(part, ACCESSIBLE, "GetChildren", &())
            .unwrap_or_default();
        refs.into_iter()
            .map(|(bus, path)| Part {
                bus,
                path: path.as_str().to_string(),
            })
            .filter(|p| !p.path.ends_with("/null"))
            .collect()
    }

    fn states(&self, part: &Part) -> Vec<u32> {
        self.call(part, ACCESSIBLE, "GetState", &())
            .unwrap_or_default()
    }

    fn extents(&self, part: &Part, of_screen: bool) -> Option<[i32; 4]> {
        let from: u32 = if of_screen { 0 } else { 1 };
        let (x, y, w, h): (i32, i32, i32, i32) =
            self.call(part, COMPONENT, "GetExtents", &(from,))?;
        (w > 0 && h > 0).then_some([x, y, w, h])
    }

    fn pid(&self, bus: &str) -> Option<u32> {
        const BUS: (&str, &str) = ("org.freedesktop.DBus", "/org/freedesktop/DBus");
        self.bus
            .ask(BUS, BUS.0, "GetConnectionUnixProcessID", &(bus,))
            .ok()
    }

    /// The windows of programs that tell about themselves, on screen now.
    fn frames(&self) -> Vec<Frame> {
        let root = Part {
            bus: REGISTRY.into(),
            path: ROOT.into(),
        };
        let mut frames = Vec::new();
        for app in self.children(&root) {
            let Some(pid) = self.pid(&app.bus).filter(|pid| !is_ours(*pid)) else {
                continue;
            };
            let mut program = None;
            for part in self.children(&app) {
                let states = self.states(&part);
                if !has(&states, SHOWING) {
                    continue;
                }
                let program = program.get_or_insert_with(|| self.name(&app)).clone();
                frames.push(Frame {
                    title: self.name(&part),
                    program,
                    pid,
                    active: has(&states, ACTIVE),
                    part,
                });
            }
        }
        frames
    }

    /// The parts of a window that can be used, the outer ones first.
    fn things(&mut self, frame: &Part, origin: Option<(i32, i32)>, look: &mut Look, end: Instant) {
        let of_screen = origin.is_none();
        let mut seen = HashSet::new();
        let mut next = VecDeque::from([frame.clone()]);
        while let Some(part) = next.pop_front() {
            if look.things.len() >= MOST || Instant::now() > end {
                look.more = true;
                return;
            }
            for child in self.children(&part) {
                if !seen.insert(child.clone()) {
                    continue;
                }
                let states = self.states(&child);
                if !has(&states, SHOWING) {
                    continue;
                }
                next.push_back(child.clone());
                let role: u32 = self.call(&child, ACCESSIBLE, "GetRole", &()).unwrap_or(0);
                if role == PAGE && self.children(&child).is_empty() {
                    self.unfinished = true;
                }
                let Some(kind) = kind(role, has(&states, EDITABLE_STATE)) else {
                    continue;
                };
                let name = one_line(&self.name(&child), 60);
                let field = kind.ends_with("field");
                if name.is_empty() && !field {
                    continue;
                }
                let value = if field && role != PASSWORD {
                    self.call::<_, String>(&child, TEXT, "GetText", &(0i32, 80i32))
                        .map(|t| one_line(&t, 60))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let told = [
                    (CHECKED, "checked"),
                    (SELECTED, "selected"),
                    (FOCUSED, "focused"),
                    (EXPANDED, "open"),
                ];
                let mut words: Vec<_> = told
                    .iter()
                    .filter(|(bit, _)| has(&states, *bit))
                    .map(|(_, word)| *word)
                    .collect();
                if !has(&states, SENSITIVE) {
                    words.push("disabled");
                }
                let place = self.extents(&child, of_screen).map(|[x, y, w, h]| {
                    let (left, top) = origin.unwrap_or_default();
                    [left + x, top + y, w, h]
                });
                if name.is_empty() && place.is_none() {
                    continue;
                }
                self.unfinished |= place.is_none();
                look.things.push(Thing {
                    kind,
                    name,
                    value,
                    states: words,
                    // Without a window list, places are only known on X11.
                    place: place.filter(|_| origin.is_some() || !crate::on_wayland()),
                });
                self.parts.push((child, role == PASSWORD));
                if look.things.len() >= MOST {
                    break;
                }
            }
        }
    }
}

struct Frame {
    title: String,
    program: String,
    pid: u32,
    active: bool,
    part: Part,
}

/// This program and the app that started it.
fn is_ours(pid: u32) -> bool {
    pid == std::process::id() || pid == std::os::unix::process::parent_id()
}

/// Which window of the desktop's list this frame is.
fn placed<'a>(frame: &Frame, size: Option<[i32; 4]>, windows: &'a [Placed]) -> Option<&'a Placed> {
    let own = || windows.iter().filter(|w| w.pid == frame.pid);
    let fits = |w: &&Placed| {
        size.is_some_and(|s| (w.place[2] - s[2]).abs() <= 2 && (w.place[3] - s[3]).abs() <= 2)
    };
    own()
        .find(|w| !frame.title.is_empty() && w.title == frame.title)
        .or_else(|| own().find(fits))
        .or_else(|| {
            let mut own = own().filter(|w| w.normal);
            own.next().filter(|_| own.next().is_none())
        })
}

/// The window that is worked in: the one with the keyboard, or the topmost when that is with the
/// assistant's bubble.
fn front(windows: &[Placed], wanted: impl Fn(&str, &str) -> bool) -> Option<&Placed> {
    let mut fit = windows
        .iter()
        .filter(|w| w.normal && wanted(&w.title, &w.program));
    let topmost = fit.next()?;
    let mut all = std::iter::once(topmost).chain(fit);
    Some(all.find(|w| w.active).unwrap_or(topmost))
}

impl Atspi {
    fn look_once(&mut self, window: Option<&str>) -> Result<Look> {
        self.parts.clear();
        self.unfinished = false;
        // The topmost first; empty on desktops that do not tell.
        let mut placed_windows = windows::list(&self.session, &self.script).unwrap_or_default();
        placed_windows.retain(|w| !is_ours(w.pid) || w.normal);
        let mut frames = self.frames();
        if self.fresh {
            self.fresh = false;
            let end = Instant::now() + WAKE;
            let front = front(&placed_windows, |_, _| true).map(|w| w.pid);
            let told = |frames: &[Frame]| match front {
                Some(pid) => is_ours(pid) || frames.iter().any(|f| f.pid == pid),
                None => !frames.is_empty(),
            };
            while !told(&frames) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(100));
                frames = self.frames();
            }
        }

        let mut look = Look::default();
        let wanted = |title: &str, program: &str| match window {
            Some(what) => is_called(title, program, what),
            None => true,
        };
        let front = front(&placed_windows, wanted).cloned();
        // Without a window list, the programs say themselves which one is in front.
        let target = match &front {
            Some(w) => frames
                .iter()
                .find(|f| f.pid == w.pid && f.title == w.title)
                .or_else(|| frames.iter().find(|f| f.pid == w.pid)),
            None => frames
                .iter()
                .filter(|f| wanted(&f.title, &f.program))
                .max_by_key(|f| f.active),
        };
        if window.is_some() && front.is_none() && target.is_none() {
            return Err("there is no such window".into());
        }

        if placed_windows.is_empty() {
            look.windows = frames
                .iter()
                .filter(|f| !f.title.is_empty())
                .map(|f| Window {
                    title: one_line(&f.title, 80),
                    program: one_line(&f.program, 40),
                    looked_into: target.is_some_and(|t| t.part == f.part),
                    place: None,
                })
                .collect();
        } else {
            look.windows = placed_windows
                .iter()
                .filter(|w| w.normal)
                .map(|w| Window {
                    title: one_line(&w.title, 80),
                    program: one_line(&w.program, 40),
                    looked_into: front.as_ref() == Some(w),
                    place: Some(w.place),
                })
                .collect();
        }

        if let Some(target) = target {
            let end = Instant::now() + LOOK;
            // Menus and dialogs of the program are windows of their own, on top of it.
            let mut order: Vec<&Frame> = frames
                .iter()
                .filter(|f| f.pid == target.pid && f.part != target.part && f.title.is_empty())
                .collect();
            order.push(target);
            for frame in order {
                let size = self.extents(&frame.part, false);
                // Programs that draw their own shadow count from its edge, and say how wide it is.
                let shadow = size.map_or((0, 0), |s| (s[0], s[1]));
                let origin = placed(frame, size, &placed_windows)
                    .map(|w| (w.place[0] - shadow.0, w.place[1] - shadow.1));
                let part = frame.part.clone();
                self.things(&part, origin, &mut look, end);
            }
        }
        Ok(look)
    }
}

impl Apps for Atspi {
    fn look(&mut self, window: Option<&str>) -> Result<Look> {
        let fresh = self.fresh;
        let mut look = self.look_once(window)?;
        // Programs that just started telling do so bit by bit, web pages last. Settled is the same
        // thing three times, with nothing unfinished in it.
        let mut same = 0;
        for _ in 0..if fresh { 12 } else { 0 } {
            std::thread::sleep(WAKE / 5);
            let again = self.look_once(window)?;
            same = if again.things == look.things {
                same + 1
            } else {
                0
            };
            look = again;
            if same >= 2 && !self.unfinished {
                break;
            }
        }
        Ok(look)
    }

    fn press(&mut self, i: usize) -> Result<bool> {
        let (part, _) = self.parts.get(i).ok_or("there is no such number")?;
        let count: i32 = self.property(part, ACTION, "NActions").unwrap_or(0);
        let names: Vec<String> = (0..count.clamp(0, 12))
            .map(|n| {
                self.call::<_, String>(part, ACTION, "GetName", &(n,))
                    .unwrap_or_default()
            })
            .map(|n| crate::apps::plain(&n))
            .collect();
        let Some(n) = PRESSES
            .iter()
            .find_map(|p| names.iter().position(|n| n == p))
        else {
            return Ok(false);
        };
        // Some answer only once a dialog they opened is closed again: no answer is fine.
        let refused = self.call::<_, bool>(part, ACTION, "DoAction", &(n as i32,)) == Some(false);
        std::thread::sleep(PRESSED);
        Ok(!refused)
    }

    fn fill(&mut self, i: usize, text: &str) -> Result<bool> {
        let (part, password) = self.parts.get(i).ok_or("there is no such number")?;
        if *password {
            return Err("this is a password field: leave it to the user".into());
        }
        let done = self.call::<_, bool>(part, EDITABLE, "SetTextContents", &(text,)) == Some(true);
        if !done {
            return Ok(false);
        }
        // Some say yes and do nothing.
        let now: Option<String> = self.call(part, TEXT, "GetText", &(0i32, -1i32));
        Ok(now.is_none_or(|now| now.trim_end() == text.trim_end()))
    }

    fn raise(&mut self, window: &str) -> Result<bool> {
        windows::raise(&self.session, &self.script, window)
    }

    fn take_keyboard(&mut self) {
        // Desktops that cannot do this keep the keyboard where it is.
        let _ = windows::take_keyboard(&self.session, &self.script);
    }
}

impl Drop for Atspi {
    fn drop(&mut self) {
        if self.turned_on {
            self.tell_programs(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_state_bits() {
        let states = [1 << ACTIVE | 1 << SHOWING, 0];
        assert!(has(&states, SHOWING) && has(&states, ACTIVE));
        assert!(!has(&states, CHECKED) && !has(&[], SHOWING) && !has(&states, 90));
    }

    #[test]
    fn the_window_in_front_is_never_the_bubble() {
        let window = |title: &str, active, normal| Placed {
            title: title.into(),
            program: "p".into(),
            pid: 1,
            active,
            normal,
            place: [0, 0, 9, 9],
        };
        let title = |all: &[Placed]| front(all, |_, _| true).map(|w| w.title.clone());
        let bubble = window("", true, false);
        let all = [
            bubble.clone(),
            window("A", false, true),
            window("B", false, true),
        ];
        assert_eq!(title(&all).as_deref(), Some("A"));
        let all = [window("A", false, true), window("B", true, true)];
        assert_eq!(title(&all).as_deref(), Some("B"));
        assert_eq!(title(&[bubble]), None);
    }

    #[test]
    fn a_frame_is_matched_to_its_window() {
        let window = |title: &str, pid, w| Placed {
            title: title.into(),
            program: "p".into(),
            pid,
            active: false,
            normal: true,
            place: [5, 5, w, 100],
        };
        let frame = |title: &str| Frame {
            title: title.into(),
            program: "p".into(),
            pid: 1,
            active: false,
            part: Part {
                bus: String::new(),
                path: String::new(),
            },
        };
        let all = [window("A", 2, 50), window("B", 1, 70), window("C", 1, 90)];
        assert_eq!(placed(&frame("C"), None, &all), Some(&all[2]));
        let size = Some([0, 0, 70, 100]);
        assert_eq!(placed(&frame("?"), size, &all), Some(&all[1]));
        // Two could be it.
        assert_eq!(placed(&frame("?"), None, &all), None);
        assert_eq!(placed(&frame("?"), None, &all[..2]), Some(&all[1]));
    }
}
