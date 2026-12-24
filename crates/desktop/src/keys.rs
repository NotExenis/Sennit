//! Key names as the agent writes them ("ctrl+shift+s", "Enter", "f5").

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Key {
    Char(char),
    Ctrl,
    Alt,
    Shift,
    /// Windows key, Command on a Mac.
    Super,
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    F(u8),
}

/// Reads a key combination. The keys are pressed in this order and released in reverse.
pub fn parse_combo(text: &str) -> Result<Vec<Key>, String> {
    let text = text.trim();
    let mut keys = Vec::new();
    // A plus is also a key: "+" and "ctrl++".
    let (rest, plus) = match text.strip_suffix('+') {
        Some(rest) if rest.is_empty() || rest.ends_with('+') => (rest.trim_end_matches('+'), true),
        _ => (text, false),
    };
    if !rest.is_empty() {
        for name in rest.split('+') {
            keys.push(parse_key(name.trim())?);
        }
    }
    if plus {
        keys.push(Key::Char('+'));
    }
    if keys.is_empty() {
        return Err("no key given".into());
    }
    Ok(keys)
}

fn parse_key(name: &str) -> Result<Key, String> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        // "ctrl+S" means the S key; Shift is written out.
        return Ok(Key::Char(c.to_lowercase().next().unwrap_or(c)));
    }
    let lower = name.to_ascii_lowercase().replace(['_', '-', ' '], "");
    if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        if (1..=12).contains(&n) {
            return Ok(Key::F(n));
        }
    }
    Ok(match lower.as_str() {
        "ctrl" | "control" => Key::Ctrl,
        "alt" | "option" | "opt" => Key::Alt,
        "shift" => Key::Shift,
        "super" | "meta" | "win" | "windows" | "cmd" | "command" => Key::Super,
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "esc" | "escape" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "insert" | "ins" => Key::Insert,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" | "pgdown" => Key::PageDown,
        "up" | "arrowup" => Key::Up,
        "down" | "arrowdown" => Key::Down,
        "left" | "arrowleft" => Key::Left,
        "right" | "arrowright" => Key::Right,
        "space" => Key::Char(' '),
        "plus" => Key::Char('+'),
        "minus" => Key::Char('-'),
        _ => return Err(format!("unknown key \u{201c}{name}\u{201d}")),
    })
}

/// The X11 keysym, which the Wayland portal uses too.
#[cfg(target_os = "linux")]
pub fn keysym(key: Key) -> i32 {
    match key {
        Key::Char(c) => char_keysym(c),
        Key::Ctrl => 0xffe3,
        Key::Alt => 0xffe9,
        Key::Shift => 0xffe1,
        Key::Super => 0xffeb,
        Key::Enter => 0xff0d,
        Key::Tab => 0xff09,
        Key::Escape => 0xff1b,
        Key::Backspace => 0xff08,
        Key::Delete => 0xffff,
        Key::Insert => 0xff63,
        Key::Home => 0xff50,
        Key::End => 0xff57,
        Key::PageUp => 0xff55,
        Key::PageDown => 0xff56,
        Key::Up => 0xff52,
        Key::Down => 0xff54,
        Key::Left => 0xff51,
        Key::Right => 0xff53,
        Key::F(n) => 0xffbd + i32::from(n),
    }
}

#[cfg(target_os = "linux")]
fn char_keysym(c: char) -> i32 {
    match c {
        '\n' | '\r' => 0xff0d,
        '\t' => 0xff09,
        // The euro sign keeps its older name in keyboard layouts.
        '\u{20ac}' => 0x20ac,
        ' '..='~' | '\u{a0}'..='\u{ff}' => c as i32,
        _ => 0x0100_0000 | c as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_combinations() {
        assert_eq!(
            parse_combo("Ctrl+Shift+S").unwrap(),
            [Key::Ctrl, Key::Shift, Key::Char('s')]
        );
        assert_eq!(parse_combo("Page_Down").unwrap(), [Key::PageDown]);
        assert_eq!(parse_combo("cmd+f12").unwrap(), [Key::Super, Key::F(12)]);
        assert_eq!(parse_combo("+").unwrap(), [Key::Char('+')]);
        assert_eq!(parse_combo("ctrl++").unwrap(), [Key::Ctrl, Key::Char('+')]);
        for bad in ["", "ctrl+", "f13", "hello", "a++b"] {
            assert!(parse_combo(bad).is_err(), "{bad}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn keysyms_match_x11() {
        assert_eq!(keysym(Key::Char('a')), 0x61);
        assert_eq!(keysym(Key::Char('é')), 0xe9);
        assert_eq!(keysym(Key::Char('ł')), 0x0100_0142);
        assert_eq!(keysym(Key::F(1)), 0xffbe);
        assert_eq!(keysym(Key::Char('\n')), 0xff0d);
    }
}
