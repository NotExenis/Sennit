//! What the pop-up after an update tells the user. Written by hand for each release: only what
//! changes how someone uses the app, in plain words. The rest is in `packaging/release-notes.md`.
use crate::update::{is_newer, parse_version};

/// Settings key holding the newest version whose notes were shown (or that was installed first).
const SEEN: &str = "seen_version";

pub struct Notes {
    pub version: &'static str,
    /// Title and one or two sentences. Empty when nothing is worth a pop-up: then none is shown.
    pub items: &'static [(&'static str, &'static str)],
}

/// Newest first. Every release has an entry (a test compares the first one with `Cargo.toml`).
pub const RELEASES: &[Notes] = &[Notes {
    version: "0.1.24",
    items: &[
        (
            "Agent view",
            "A second layout for working with AI: your chats on the left, the open chat in the \
             middle, the files it changed on the right. Switch between Editor and Agent at the \
             top of the window.",
        ),
        (
            "Proof view is stricter",
            "“Proven” now means a test really failed without the change. A change that only stops \
             the project from compiling is marked “build only”, and a file your check never looks \
             at “not read”.",
        ),
        (
            "The assistant stays closed",
            "Its round microphone button no longer comes back by itself when Sennit starts.",
        ),
        (
            "This pop-up",
            "After an update, Sennit shows the bigger changes once. You can read them again in \
             Settings > About.",
        ),
    ],
}];

/// The notes of `releases` to show in version `current`: everything newer than `seen`, or only
/// the current version's when it is not known which version ran before.
fn unseen<'a>(releases: &'a [Notes], seen: Option<&str>, current: &str) -> Vec<&'a Notes> {
    releases
        .iter()
        .filter(|n| !n.items.is_empty() && !is_newer(current, n.version))
        .filter(|n| match seen {
            Some(seen) => is_newer(seen, n.version),
            None => n.version == current,
        })
        .collect()
}

/// The notes to show at this start, if the app was updated since the last one. Remembers the
/// version, so they come once. A first start has nothing to catch up on and shows none.
pub fn take_unseen(db: &store::Db, current: &str) -> Vec<&'static Notes> {
    let read = |key| db.get_setting(key).ok().flatten();
    let seen = read(SEEN).filter(|v| parse_version(v).is_some());
    // Versions before this pop-up did not write `SEEN`, but left other traces of being used.
    let used = seen.is_some()
        || read(crate::session::SETTING).is_some()
        || db.list_accounts().is_ok_and(|a| !a.is_empty());
    // Going back to an older version keeps the newer mark, so nothing is shown twice.
    let newer = seen.as_deref().is_none_or(|s| is_newer(s, current));
    // Not remembered means it would come back at every start: then rather not at all.
    if !newer || db.set_setting(SEEN, current).is_err() || !used {
        return Vec::new();
    }
    unseen(RELEASES, seen.as_deref(), current)
}

/// The newest notes there are, for reading them again.
pub fn latest() -> Vec<&'static Notes> {
    RELEASES
        .iter()
        .find(|n| !n.items.is_empty())
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CURRENT: &str = crate::update::CURRENT;

    #[test]
    fn this_version_has_notes() {
        assert_eq!(
            RELEASES[0].version, CURRENT,
            "add an entry for this version to RELEASES in whats_new.rs (see docs/RELEASING.md)"
        );
        for pair in RELEASES.windows(2) {
            assert!(is_newer(pair[1].version, pair[0].version), "newest first");
        }
        // A pop-up, not a list of everything.
        assert!(RELEASES.iter().all(|n| n.items.len() <= 5));
    }

    #[test]
    fn shows_what_was_skipped_and_nothing_older() {
        let note = |version, items| Notes { version, items };
        let some: &[(&str, &str)] = &[("a", "b")];
        let list = [
            note("0.1.10", some),
            note("0.1.9", &[]),
            note("0.1.8", some),
            note("0.1.7", some),
        ];
        let shown = |seen, current| -> Vec<&str> {
            unseen(&list, seen, current)
                .iter()
                .map(|n| n.version)
                .collect()
        };
        assert_eq!(shown(Some("0.1.7"), "0.1.10"), ["0.1.10", "0.1.8"]);
        assert_eq!(shown(Some("0.1.8"), "0.1.9"), [""; 0], "nothing to tell");
        assert_eq!(shown(Some("0.1.10"), "0.1.10"), [""; 0]);
        assert_eq!(shown(None, "0.1.10"), ["0.1.10"]);
    }

    #[test]
    fn comes_once_after_an_update_and_never_on_a_first_start() {
        let first = store::Db::open_in_memory().unwrap();
        assert!(take_unseen(&first, CURRENT).is_empty());
        assert_eq!(first.get_setting(SEEN).unwrap().unwrap(), CURRENT);
        // Using the app after that first start does not make it an update.
        first.set_setting(crate::session::SETTING, "{}").unwrap();
        assert!(take_unseen(&first, CURRENT).is_empty());

        // From a version that did not have the pop-up yet.
        let old = store::Db::open_in_memory().unwrap();
        old.set_setting(crate::session::SETTING, "{}").unwrap();
        assert_eq!(take_unseen(&old, CURRENT)[0].version, CURRENT);
        assert!(take_unseen(&old, CURRENT).is_empty());

        // An older version in between leaves the mark alone.
        assert!(take_unseen(&old, "0.0.1").is_empty());
        assert_eq!(old.get_setting(SEEN).unwrap().unwrap(), CURRENT);
    }
}
