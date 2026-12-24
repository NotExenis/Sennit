//! Short requests that need no model: they are done at once. Anything that is not exactly one of
//! these goes to the model.
use super::lines::Command;

/// What to do for `text`, if it is one of the short requests.
pub fn find(text: &str) -> Option<Command> {
    let said = tidy(text);
    let key = |mac: &str, other: &str| {
        let keys = if cfg!(target_os = "macos") {
            mac
        } else {
            other
        };
        Some(Command::Key(keys.into()))
    };
    match said.as_str() {
        "scroll down"
        | "page down"
        | "scroll down a bit"
        | "scroll naar beneden"
        | "naar beneden scrollen" => key("PageDown", "PageDown"),
        "scroll up"
        | "page up"
        | "scroll up a bit"
        | "scroll naar boven"
        | "naar boven scrollen" => key("PageUp", "PageUp"),
        "scroll to the top" | "go to the top" | "helemaal naar boven" => key("cmd+Up", "ctrl+Home"),
        "scroll to the bottom" | "go to the bottom" | "helemaal naar beneden" => {
            key("cmd+Down", "ctrl+End")
        }
        "next tab" | "volgende tab" | "volgend tabblad" => key("ctrl+Tab", "ctrl+Tab"),
        "previous tab" | "vorige tab" | "vorig tabblad" => key("ctrl+shift+Tab", "ctrl+shift+Tab"),
        "new tab" | "open a new tab" | "nieuwe tab" | "nieuw tabblad" => key("cmd+t", "ctrl+t"),
        "zoom in" | "inzoomen" => key("cmd+=", "ctrl+="),
        "zoom out" | "uitzoomen" => key("cmd+-", "ctrl+-"),
        "go back" | "ga terug" => key("cmd+[", "alt+Left"),
        "go forward" | "ga vooruit" => key("cmd+]", "alt+Right"),
        "undo" | "undo that" | "ongedaan maken" | "maak ongedaan" => key("cmd+z", "ctrl+z"),
        _ => program(&said).map(Command::Open),
    }
}

/// "open deadlock" -> "deadlock". More than a name is a task for the model.
fn program(said: &str) -> Option<String> {
    const OPEN: [&str; 6] = [
        "open up ",
        "open ",
        "start up ",
        "start ",
        "launch ",
        "boot up ",
    ];
    // Words that make it more than a name.
    const MORE: [&str; 24] = [
        "and", "then", "in", "on", "to", "with", "for", "from", "my", "a", "an", "new", "this",
        "that", "it", "en", "dan", "met", "naar", "mijn", "een", "nieuwe", "dit", "deze",
    ];
    let name = OPEN.iter().find_map(|o| said.strip_prefix(o))?;
    let name = ["the ", "de ", "het "]
        .iter()
        .find_map(|a| name.strip_prefix(a))
        .unwrap_or(name);
    let name = [" app", " game", " program"]
        .iter()
        .find_map(|a| name.strip_suffix(a))
        .unwrap_or(name)
        .trim();
    let words: Vec<&str> = name.split(' ').collect();
    let fine = !name.is_empty() && words.len() <= 4 && !words.iter().any(|w| MORE.contains(w));
    fine.then(|| name.to_string())
}

/// In small letters, without politeness and without the marks speech recognition adds.
fn tidy(text: &str) -> String {
    let small = text.trim().to_lowercase();
    // A comma or a full stop inside means more than one thing was said.
    let mut said = small
        .trim_end_matches(['.', '!', '?', ' '])
        .replace(", please", " please")
        .replace(", alsjeblieft", " alsjeblieft");
    for start in [
        "please ",
        "hey ",
        "can you ",
        "could you ",
        "kun je ",
        "kan je ",
    ] {
        if let Some(rest) = said.strip_prefix(start) {
            said = rest.trim_start_matches([',', ' ']).to_string();
        }
    }
    for end in [
        " please",
        " for me",
        " voor me",
        " voor mij",
        " alsjeblieft",
        " now",
        " eens",
    ] {
        if let Some(rest) = said.strip_suffix(end) {
            said = rest.trim_end().to_string();
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_programs_by_name() {
        let opens = |text: &str| match find(text) {
            Some(Command::Open(name)) => name,
            other => panic!("{text}: {other:?}"),
        };
        assert_eq!(opens("open up deadlock for me"), "deadlock");
        assert_eq!(opens("Open Deadlock."), "deadlock");
        assert_eq!(opens("Can you open the Firefox app, please?"), "firefox");
        assert_eq!(opens("start system settings"), "system settings");
        assert_eq!(opens("Start de Steam app"), "steam");
    }

    #[test]
    fn everything_longer_goes_to_the_model() {
        for text in [
            "open the settings and turn on dark mode",
            "open a file",
            "open it",
            "open",
            "scroll down until you see the price",
            "what does this say?",
            "start a timer for ten minutes",
        ] {
            assert_eq!(find(text), None, "{text}");
        }
    }

    #[test]
    fn presses_the_usual_keys() {
        assert_eq!(find("Scroll down."), Some(Command::Key("PageDown".into())));
        assert_eq!(
            find("next tab please"),
            Some(Command::Key("ctrl+Tab".into()))
        );
        assert_eq!(find("Volgende tab"), Some(Command::Key("ctrl+Tab".into())));
    }
}
