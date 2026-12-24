//! What programs tell about themselves: their windows, and the buttons and fields in them. It lets
//! the agent press a button by name, also in a window that is covered, with the mouse left alone.
//! Systems and programs that tell nothing are worked with by picture only.
use crate::Result;

/// Something in a window that can be used.
#[derive(Debug, Clone, PartialEq)]
pub struct Thing {
    /// What kind it is: "button", "text field", ...
    pub kind: &'static str,
    pub name: String,
    /// What is in a field.
    pub value: String,
    /// "checked", "focused", ...
    pub states: Vec<&'static str>,
    /// Left, top, width and height on the desktop, when that is known.
    pub place: Option<[i32; 4]>,
}

/// A window, and whether it is the one looked into.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub title: String,
    pub program: String,
    pub looked_into: bool,
    /// Left, top, width and height on the desktop, when that is known.
    pub place: Option<[i32; 4]>,
}

#[derive(Debug, Default)]
pub struct Look {
    pub windows: Vec<Window>,
    /// Numbered from 1 in this order for the agent.
    pub things: Vec<Thing>,
    /// There was more than is listed.
    pub more: bool,
}

pub trait Apps {
    /// Looks into the window in front, or into the one whose title or program has `window` in it.
    fn look(&mut self, window: Option<&str>) -> Result<Look>;
    /// Presses thing `i` (from 0) of the last look. `Ok(false)`: it cannot be pressed this way.
    fn press(&mut self, i: usize) -> Result<bool>;
    /// Replaces what is in field `i`. `Ok(false)`: it cannot be filled this way.
    fn fill(&mut self, i: usize, text: &str) -> Result<bool>;
    /// Brings a window to the front. `Ok(false)`: there is none like it, or no way to.
    fn raise(&mut self, window: &str) -> Result<bool>;
    /// Gives the keyboard to the window in front when the assistant's own bubble has it, so keys
    /// do not end up there.
    fn take_keyboard(&mut self) {}
}

/// What this system offers, if anything.
pub fn open(state_dir: &std::path::Path) -> Option<Box<dyn Apps>> {
    #[cfg(target_os = "linux")]
    return match crate::linux::apps::Atspi::open(state_dir) {
        Ok(apps) => Some(Box::new(apps)),
        Err(e) => {
            eprintln!("no list of buttons: {e}");
            None
        }
    };
    #[cfg(not(target_os = "linux"))]
    {
        let _ = state_dir;
        None
    }
}

/// `what` names this window: part of its title or program, whatever the case.
#[cfg(any(target_os = "linux", test))]
pub fn is_called(title: &str, program: &str, what: &str) -> bool {
    let what = plain(what);
    !what.is_empty() && (plain(title).contains(&what) || plain(program).contains(&what))
}

/// Only letters and digits, in lower case: "Dead lock." and "deadlock" are the same.
pub fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Text from a program on one line of a sane length, so it cannot pass for more than one thing.
#[cfg(any(target_os = "linux", test))]
pub fn one_line(text: &str, most: usize) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = words.replace('"', "'");
    if clean.chars().count() <= most {
        return clean;
    }
    clean.chars().take(most).chain(['…']).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_are_found_by_a_part_of_their_name() {
        assert!(is_called("Inbox - Mail", "thunderbird", "Thunder Bird"));
        assert!(is_called("Inbox - Mail", "thunderbird", "inbox"));
        assert!(!is_called("Inbox - Mail", "thunderbird", "firefox"));
        assert!(!is_called("Inbox", "x", " . "));
    }

    #[test]
    fn names_stay_on_one_line() {
        assert_eq!(one_line("a \"b\"\n#4 button", 40), "a 'b' #4 button");
        assert_eq!(one_line("abcdef", 3), "abc…");
    }
}
