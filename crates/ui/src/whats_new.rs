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
pub const RELEASES: &[Notes] = &[
Notes {
    version: "0.1.33",
    items: &[
        (
            "Claude works on the server",
            "Open a folder on a server and Claude's commands, reading and edits run there. \
             The chat shows SSH: you@server. You install nothing on the server and do not \
             sign in to Claude there.",
        ),
        (
            "Questions name the server",
            "Always allow counts only for that server. Signed in as root, the chat says so \
             and asks before each change. Stop ends the command on the server too.",
        ),
        (
            "If the connection drops",
            "Nothing runs on this computer instead. Reconnect, and the chat goes on. \
             Cursor, OpenAI and the assistant on screen still use a mount of the folder.",
        ),
    ],
},
Notes {
    version: "0.1.32",
    items: &[
        (
            "Panes: programs beside your chat",
            "A program can fill a column next to the chat, such as a chart to point at or test \
             results. Install Panes on the Extensions page and Claude can open, write and use them.",
        ),
        (
            "You decide what runs",
            "Sennit shows a pane program's command and asks before it runs. The program has no \
             internet. Your programs are under Settings > Panes.",
        ),
        (
            "Better suggestions while typing",
            "The description now stands next to the list. Functions, loops and other basic blocks \
             are offered in eleven languages, also without a language server.",
        ),
    ],
},
Notes {
    version: "0.1.31",
    items: &[
        (
            "Ask, Plan or Edit",
            "The first button below the message box says what the agent may do in a chat: only \
             answer, write a plan you can change first, or edit files.",
        ),
        (
            "Nothing gets lost",
            "Editing a message or redoing a reply keeps the old version. The buttons on a message \
             also start a new chat from there, or put your files back to how they were.",
        ),
        (
            "Get a second opinion",
            "The button with two people on a reply asks another of your accounts what it thinks \
             of it. It can read your files, but not edit them.",
        ),
        (
            "Keep your chats in order",
            "Right-click a chat in the list to pin, tag or archive it. Bookmark a message and \
             find it again with Ctrl+Shift+B.",
        ),
        (
            "See how full a chat is",
            "Claude chats show how much the agent has in mind. Click it to go on in a fresh \
             session from a summary, which saves tokens in long chats.",
        ),
    ],
},
Notes {
    version: "0.1.30",
    items: &[
        (
            "Your unfinished replies survive a crash",
            "If Sennit or the computer stops during a reply, what was written so far is back in \
             the chat the next time you start.",
        ),
        (
            "Smoother chat",
            "Replies flow in evenly, and the view stays put when you scroll up. A message you \
             send during a reply shows in the chat at once. There is a scroll bar too.",
        ),
        (
            "Find things in a chat",
            "Ctrl+F in the chat searches the whole conversation. Alt+PageUp and Alt+PageDown go \
             to your previous and next message.",
        ),
        (
            "Do more from a reply",
            "Click a file path to open it, or a tool call to see its output. Code blocks have \
             buttons to apply them to a file, insert them or run them.",
        ),
        (
            "Add things to a message",
            "Type @ for files, functions, problems, git changes or terminal output. Ctrl+L in the \
             editor sends the selected code to the chat.",
        ),
    ],
},
Notes {
    version: "0.1.29",
    items: &[
        (
            "Install language servers",
            "The Extensions page now lists servers for Rust, TypeScript, Python, C++, Go and more. \
             Press Install for problems, completion and go to definition in your code. Some need \
             Node.js or Go.",
        ),
        (
            "See why there is no code help",
            "Click the language server's name in the status bar. It opens the right server, with \
             the reason if it does not work.",
        ),
        (
            "Paste in the terminal with Ctrl+V",
            "Cmd+V on macOS. Choose another key in Settings > Keyboard. Ctrl+Shift+V did \
             nothing before and works now too.",
        ),
        (
            "Limits of OpenAI accounts",
            "Settings > Usage shows how much of an OpenAI account's limits is used, as it does \
             for Claude accounts.",
        ),
        (
            "PHP and Rattle",
            "PHP files get colors, code help and formatting. Rattle files and their proofs have \
             early support.",
        ),
    ],
},
Notes {
    version: "0.1.28",
    items: &[
        (
            "Save and share your look",
            "Settings > Appearance keeps your theme, colors, fonts and background under a name, \
             and can export them to a file for another computer. It can also follow your \
             system's light and dark mode.",
        ),
        (
            "Zen mode",
            "F11 leaves only the code, or only the chat in the Agent view, on the whole screen. \
             Press it again to bring everything back.",
        ),
        (
            "Tell projects and accounts apart",
            "Give a project its own theme or accent color in Settings > Appearance. Click an \
             account's circle on the Accounts page to give it a color.",
        ),
        (
            "Arrange it your way",
            "Right-click the left bar or the status bar to hide what you do not use. Corners, \
             list spacing, line spacing and the style of the chat are in Settings.",
        ),
        (
            "Adding an account on Windows",
            "Signing in could fail with “The request is not supported”. That should be fixed \
             now.",
        ),
    ],
},
Notes {
    version: "0.1.27",
    items: &[
        (
            "Ten themes",
            "Pick a dark or light theme in Settings > Appearance. Colors you chose yourself stay \
             on top of it.",
        ),
        (
            "Code colors of their own",
            "Eight sets of colors for code only go with any theme. Choose one in Settings > \
             Appearance.",
        ),
        (
            "Updating on Windows works again",
            "“Run installer” could not find the installer it had just downloaded. From this \
             version on, updates from Settings > About install again.",
        ),
    ],
},
Notes {
    version: "0.1.26",
    items: &[
        (
            "A faster assistant on your screen",
            "It works ahead while a page or program is still opening, and waits only as long as \
             needed. On Linux it also presses buttons by name in Chrome, VS Code and the like, if \
             they were started while it was at work.",
        ),
        (
            "Untitled files and Save As",
            "Ctrl+N starts a new file without a name, and Ctrl+Shift+S saves any file under \
             another one.",
        ),
        (
            "Side by side",
            "Up to six terminals fit next to each other: use the split button, or drag a tab onto \
             the terminal. A split editor can show the same file in both halves.",
        ),
        (
            "Who changed this line?",
            "Git blame in the status bar tells who last changed the line you are on. Switch it on \
             in Settings > Editor.",
        ),
        (
            "Replies are no longer read aloud",
            "The voices did not sound good enough, so this and its setting are gone. You can \
             still talk to Sennit; it answers in text.",
        ),
    ],
},
Notes {
    version: "0.1.25",
    items: &[
        (
            "Your own look",
            "Choose every color, a background picture and the fonts in Settings > Appearance. \
             The built-in light theme is gone; you can still make a light look there.",
        ),
        (
            "Claude's questions are buttons",
            "When Claude wants you to choose, click an answer or type your own above the message \
             box. Sennit can also notify you when a chat is done or needs you.",
        ),
        (
            "Changes made with commands",
            "The list of files the agent changed now includes what it did with shell commands, \
             and is still there after a restart. This needs a folder with git.",
        ),
        (
            "Find your way in code",
            "Ctrl+Shift+O lists what is in the open file, Ctrl+T finds a name in the whole \
             project, and Ctrl+. offers quick fixes. They use the language servers you have \
             installed.",
        ),
        (
            "Trash on the server",
            "Files you delete in a folder on a server can be put back: right-click in the file \
             tree and choose “Trash on the Server…”.",
        ),
    ],
},
Notes {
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
},
];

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
