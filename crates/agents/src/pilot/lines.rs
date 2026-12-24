//! The short commands the assistant's model writes, one per line, and which of them the user is
//! asked about first.

/// One thing to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Click {
        x: f64,
        y: f64,
        button: &'static str,
        count: u32,
    },
    Move(f64, f64),
    Drag([f64; 4]),
    /// Where, and wheel steps right and down.
    Scroll(f64, f64, i64, i64),
    Type(String),
    Key(String),
    Press(Target),
    Fill(Target, String),
    Open(String),
    /// Look into this window from now on.
    Window(String),
    Raise(String),
    Wait(f64),
    Zoom([f64; 4]),
    /// Point at it for the user, without touching it.
    Show(Place, String),
    Say(String),
    Ask(String),
    Done(String),
    /// Hand the task to the full agent.
    Agent(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    Thing(Target),
    At(f64, f64),
}

/// A button or field of the list. The name says what is meant: models that answer fast mix up
/// numbers, but not names. The number tells apart those with the same name.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Target {
    pub name: String,
    pub number: Option<usize>,
}

impl Target {
    /// Reads `"name" #N`, either of them alone, or the other way around, and gives what follows.
    fn read(text: &str) -> Option<(Self, &str)> {
        let mut target = Self::default();
        let mut rest = text.trim_start();
        let mut named = false;
        for _ in 0..2 {
            if let Some(after) = rest.strip_prefix('#').filter(|_| target.number.is_none()) {
                let end = after
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(after.len());
                target.number = Some(after[..end].parse().ok()?);
                rest = after[end..].trim_start();
            } else if let Some(after) = rest.strip_prefix('"').filter(|_| !named) {
                let (name, after) = after.split_once('"')?;
                target.name = name.trim().to_string();
                named = true;
                rest = after.trim_start();
            }
        }
        (named || target.number.is_some()).then_some((target, rest))
    }
}

/// Reads one line. `Ok(None)`: there is nothing on it.
pub fn parse(line: &str) -> Result<Option<Command>, String> {
    let line = line.trim();
    let line = line.strip_prefix("- ").unwrap_or(line).trim_matches('`');
    if line.is_empty() {
        return Ok(None);
    }
    let wrong = || format!("not a command: {}", short(line, 60));
    let (verb, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    let numbers = |want: usize| -> Result<Vec<f64>, String> {
        let n: Vec<f64> = words(rest).map_while(|w| w.parse().ok()).collect();
        let fine = n.len() >= want && n.iter().all(|v: &f64| v.is_finite());
        fine.then_some(n).ok_or_else(wrong)
    };
    let four = || numbers(4).map(|n| [n[0], n[1], n[2], n[3]]);
    let text = |t: &str| quoted(t).ok_or_else(wrong);
    let command = match verb.to_ascii_lowercase().as_str() {
        "click" | "double" => {
            let n = numbers(2)?;
            let mut count = if verb.eq_ignore_ascii_case("double") {
                2
            } else {
                1
            };
            let mut button = "left";
            for word in words(rest).skip(2) {
                match word {
                    "right" => button = "right",
                    "middle" => button = "middle",
                    "x2" => count = 2,
                    "x3" => count = 3,
                    _ => {}
                }
            }
            Command::Click {
                x: n[0],
                y: n[1],
                button,
                count,
            }
        }
        "move" => numbers(2).map(|n| Command::Move(n[0], n[1]))?,
        "drag" => Command::Drag(four()?),
        "scroll" => {
            let n = numbers(2)?;
            let steps = |i: usize| n.get(i).copied().unwrap_or(0.0).clamp(-50.0, 50.0) as i64;
            // `scroll X Y DOWN [RIGHT]`
            Command::Scroll(n[0], n[1], steps(3), steps(2))
        }
        "type" => Command::Type(text(rest)?),
        "key" if !rest.is_empty() => Command::Key(rest.trim_matches('"').to_string()),
        "press" => match Target::read(rest) {
            Some((target, _)) => Command::Press(target),
            // `press ctrl+l` is what other tools call it.
            None if !rest.is_empty() && !rest.contains(' ') => Command::Key(rest.to_string()),
            None => return Err(wrong()),
        },
        "fill" => {
            // An unnamed field is `fill #4 "text"`: the only text there is what to fill in.
            let texts = rest.matches('"').count();
            let (target, after) = Target::read(rest).ok_or_else(wrong)?;
            if after.is_empty() && texts <= 2 {
                let target = Target {
                    name: String::new(),
                    ..target
                };
                let start = rest.find('"').ok_or_else(wrong)?;
                target.number.ok_or_else(wrong)?;
                Command::Fill(target, text(&rest[start..])?)
            } else {
                Command::Fill(target, text(after)?)
            }
        }
        "show" => match numbers(2) {
            Ok(n) => {
                let start = rest.find('"').ok_or_else(wrong)?;
                Command::Show(Place::At(n[0], n[1]), text(&rest[start..])?)
            }
            Err(_) => {
                let (target, after) = Target::read(rest).ok_or_else(wrong)?;
                Command::Show(Place::Thing(target), text(after)?)
            }
        },
        "open" => Command::Open(text(rest)?),
        "window" => Command::Window(text(rest)?),
        "raise" => Command::Raise(text(rest)?),
        "wait" => Command::Wait((numbers(1)?[0] / 1000.0).clamp(0.0, 20.0)),
        "zoom" => Command::Zoom(four()?),
        "say" => Command::Say(text(rest)?),
        "ask" => Command::Ask(text(rest)?),
        "done" if rest.is_empty() => Command::Done(String::new()),
        "done" => Command::Done(text(rest)?),
        "agent" => Command::Agent(text(rest)?),
        _ => return Err(wrong()),
    };
    Ok(Some(command))
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split([' ', ',', '\t']).filter(|w| !w.is_empty())
}

/// The text between quotes, with `\n`, `\t`, `\"` and `\\` read. Lenient about a missing end.
fn quoted(text: &str) -> Option<String> {
    let inside = text.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = inside.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(c @ ('"' | '\\')) => out.push(c),
                Some(c) => out.extend(['\\', c]),
                None => out.push('\\'),
            },
            '"' => {
                // A quote inside that was not escaped: only the last one ends the text.
                if !chars.as_str().contains('"') {
                    break;
                }
                out.push(c);
            }
            c => out.push(c),
        }
    }
    Some(out)
}

pub fn short(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        return line;
    }
    line.chars().take(most).chain(['…']).collect()
}

/// Words on buttons that send, delete, buy or otherwise cannot be undone, in the languages the
/// app understands best. A miss is caught by the instruction to ask, so this need not be complete.
const RISKY: [&str; 74] = [
    "send",
    "submit",
    "post",
    "publish",
    "tweet",
    "share",
    "delete",
    "remove",
    "erase",
    "discard",
    "trash",
    "wipe",
    "format",
    "uninstall",
    "reset",
    "buy",
    "purchase",
    "pay",
    "order",
    "checkout",
    "subscribe",
    "unsubscribe",
    "donate",
    "transfer",
    "withdraw",
    "deactivate",
    "verzenden",
    "verzend",
    "versturen",
    "verstuur",
    "stuur",
    "plaatsen",
    "publiceren",
    "delen",
    "verwijderen",
    "verwijder",
    "wissen",
    "weggooien",
    "kopen",
    "koop",
    "betalen",
    "betaal",
    "bestellen",
    "bestel",
    "afrekenen",
    "abonneren",
    "overmaken",
    "senden",
    "absenden",
    "löschen",
    "entfernen",
    "kaufen",
    "bezahlen",
    "veröffentlichen",
    "kostenpflichtig",
    "envoyer",
    "supprimer",
    "effacer",
    "acheter",
    "payer",
    "publier",
    "commander",
    "enviar",
    "eliminar",
    "borrar",
    "comprar",
    "pagar",
    "publicar",
    "invia",
    "elimina",
    "acquista",
    "paga",
    "excluir",
    "apagar",
];

/// Pressing something with this name is asked about first. Long names are sentences and titles.
pub fn is_risky(name: &str) -> bool {
    let name = name.to_lowercase();
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words.len() <= 6 && words.iter().any(|w| RISKY.contains(w))
}

/// Keys that send a message or delete for good in most programs.
pub fn is_risky_key(keys: &str) -> bool {
    let keys = keys.to_lowercase();
    let mut parts: Vec<&str> = keys.split('+').map(str::trim).collect();
    let last = parts.pop().unwrap_or_default();
    let held = |k: &[&str]| parts.iter().any(|p| k.contains(p));
    match last {
        "enter" | "return" => held(&["ctrl", "control", "cmd", "command", "super", "meta"]),
        "delete" | "del" => held(&["shift"]),
        "backspace" => held(&["cmd", "command"]),
        _ => false,
    }
}

/// The user agreed to what was asked just before.
pub fn is_yes(text: &str) -> bool {
    const YES: [&str; 22] = [
        "yes", "yeah", "yep", "yup", "ok", "okay", "sure", "go", "do", "please", "correct", "ja",
        "jazeker", "jawel", "prima", "doe", "graag", "oui", "si", "sí", "klar", "sim",
    ];
    const NO: [&str; 10] = [
        "no", "not", "don", "nee", "niet", "stop", "wait", "wacht", "nein", "non",
    ];
    let text = text.to_lowercase();
    let words: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let first = words.first().is_some_and(|w| YES.contains(w));
    first && words.len() <= 6 && !words.iter().any(|w| NO.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(line: &str) -> Command {
        parse(line).unwrap().unwrap()
    }

    #[test]
    fn reads_the_commands() {
        let click = |x, y, button, count| Command::Click {
            x,
            y,
            button,
            count,
        };
        assert_eq!(one("click 412 230"), click(412., 230., "left", 1));
        assert_eq!(one("click 4, 5 right"), click(4., 5., "right", 1));
        assert_eq!(one("double 4 5"), click(4., 5., "left", 2));
        assert_eq!(one("scroll 10 20 3"), Command::Scroll(10., 20., 0, 3));
        let target = |name: &str, number| Target {
            name: name.into(),
            number,
        };
        let press = |name, number| Command::Press(target(name, number));
        assert_eq!(one("press \"One\" #12"), press("One", Some(12)));
        assert_eq!(one("press #12 \"One\""), press("One", Some(12)));
        assert_eq!(one("press \"One\""), press("One", None));
        assert_eq!(one("press #12"), press("", Some(12)));
        assert_eq!(one("press ctrl+l"), Command::Key("ctrl+l".into()));
        let fill = |name, number, text: &str| Command::Fill(target(name, number), text.into());
        assert_eq!(one("fill #3 \"a b\""), fill("", Some(3), "a b"));
        assert_eq!(one("fill \"To\" #3 \"a b\""), fill("To", Some(3), "a b"));
        assert_eq!(one("fill \"To\" \"a b\""), fill("To", None, "a b"));
        assert_eq!(one("fill #3 \"To\" \"\""), fill("To", Some(3), ""));
        assert_eq!(
            one("show \"Bold\" #4 \"Press this.\""),
            Command::Show(Place::Thing(target("Bold", Some(4))), "Press this.".into())
        );
        assert_eq!(
            one("show 40 50 \"Here.\""),
            Command::Show(Place::At(40., 50.), "Here.".into())
        );
        assert_eq!(one("wait 1500"), Command::Wait(1.5));
        assert_eq!(one("- `done`"), Command::Done(String::new()));
        assert_eq!(parse("  ").unwrap(), None);
        assert_eq!(parse("```").unwrap(), None);
    }

    #[test]
    fn reads_text_in_quotes() {
        let typed = |line: &str| match one(line) {
            Command::Type(t) => t,
            other => panic!("{other:?}"),
        };
        assert_eq!(typed(r#"type "a\nb \"c\" \\ d""#), "a\nb \"c\" \\ d");
        assert_eq!(
            typed(r#"type "she said "hi" to me""#),
            "she said \"hi\" to me"
        );
        assert_eq!(typed(r#"type "no end"#), "no end");
        assert_eq!(typed(r#"type "C:\Users""#), "C:\\Users");
    }

    #[test]
    fn refuses_what_is_no_command() {
        for bad in [
            "Sure, I will do that.",
            "click here",
            "click NaN 3",
            "press the button",
            "fill #x \"a\"",
            "fill \"a\"",
            "type hello",
            "show 4 5",
            "show \"Bold\"",
            "rm -rf /",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn asks_before_what_cannot_be_undone() {
        for name in [
            "Send",
            "Delete account",
            "Verwijderen",
            "Buy now",
            "Löschen",
        ] {
            assert!(is_risky(name), "{name}");
        }
        for name in [
            "Save",
            "Posts",
            "Sender",
            "How to send a parcel to another country cheaply",
            "",
        ] {
            assert!(!is_risky(name), "{name}");
        }
        assert!(is_risky_key("ctrl+Enter") && is_risky_key("shift+Delete"));
        assert!(!is_risky_key("Enter") && !is_risky_key("ctrl+s"));
    }

    #[test]
    fn knows_a_yes() {
        for yes in ["Yes.", "ja, doe maar", "Okay do it", "Sure!"] {
            assert!(is_yes(yes), "{yes}");
        }
        for no in [
            "No.",
            "yes but not that one",
            "ja maar wacht even",
            "Open the settings",
            "do you know what the weather is like today",
        ] {
            assert!(!is_yes(no), "{no}");
        }
    }
}
