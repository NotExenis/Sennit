//! Tidying text on its way in and out.

/// Longest text read aloud; the rest is on screen.
const MAX_SPOKEN: usize = 1200;

/// What the model heard, without its notes on sounds such as `[BLANK_AUDIO]` or `(music)`.
pub fn heard(text: &str) -> String {
    let mut out = String::new();
    let mut inside = None;
    for c in text.chars() {
        match (inside, c) {
            (None, '[') => inside = Some(']'),
            (None, '(') => inside = Some(')'),
            (None, c) => out.push(c),
            (Some(end), c) if c == end => inside = None,
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A Markdown reply as something to listen to: no code blocks, tables or markup.
pub fn spoken(reply: &str) -> String {
    let mut out = String::new();
    let mut code = false;
    for line in reply.lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            code = !code;
            continue;
        }
        if code || line.starts_with('|') || line.chars().all(|c| "-*_= ".contains(c)) {
            continue;
        }
        let line = line.trim_start_matches(['#', '>', '-', '*', '+', ' ']);
        let line = plain(line);
        if line.is_empty() {
            continue;
        }
        if out.chars().count() + line.chars().count() > MAX_SPOKEN {
            break;
        }
        out.push_str(&line);
        // Lines without an ending would run into each other.
        if !line.ends_with(['.', '!', '?', ':', ',', ';']) {
            out.push('.');
        }
        out.push('\n');
    }
    out.trim().to_string()
}

/// Drops emphasis and code marks, and keeps only the text of links.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        if c == '[' {
            if let Some((label, after)) = rest[1..].split_once("](") {
                if let Some((_, after)) = after.split_once(')') {
                    if !label.contains('[') {
                        out.push_str(&plain(label));
                        rest = after;
                        continue;
                    }
                }
            }
        }
        if !matches!(c, '*' | '`') {
            out.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_on_sounds_are_dropped() {
        assert_eq!(heard(" [BLANK_AUDIO]"), "");
        assert_eq!(heard(" Open it (music)  now. "), "Open it now.");
        assert_eq!(heard(" Zet de modus aan."), "Zet de modus aan.");
    }

    #[test]
    fn replies_are_made_listenable() {
        let reply = "# Done\n\nI changed **two** files, see [the docs](https://x.y/z).\n\n```rust\nfn x() {}\n```\n\n| a | b |\n|---|---|\n- `main.rs` is new\n---\nOk?";
        assert_eq!(
            spoken(reply),
            "Done.\nI changed two files, see the docs.\nmain.rs is new.\nOk?"
        );
        assert_eq!(spoken("```\nonly code\n```"), "");
        assert_eq!(spoken("a [b] c é"), "a [b] c é.");
        assert!(spoken(&"word word.\n".repeat(500)).chars().count() <= MAX_SPOKEN + 200);
    }
}
