//! Editor commands that work on whole lines or on occurrences (toggle comment, duplicate,
//! move and delete lines, select next match). Plain text in, edit out, so they can be
//! tested without an editor. Offsets are UTF-8 byte offsets, as the editor reports them.
use std::ops::Range;

/// A selection: its byte range and whether the caret is at the start.
pub(crate) type Sel = (Range<usize>, bool);

/// One change to apply: replace `range` of the old text with `text`, then select `sels`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Edit {
    pub range: Range<usize>,
    pub text: String,
    pub sels: Vec<Sel>,
}

/// How a language writes comments.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Comment {
    Line(&'static str),
    Block(&'static str, &'static str),
}

/// The comment style for a language name from `workspace::language_name`.
pub(crate) fn comment_style(lang: &str) -> Option<Comment> {
    Some(match lang {
        "rust" | "javascript" | "typescript" | "tsx" | "go" | "c" | "cpp" | "java" | "csharp"
        | "php" | "rattle" | "blood" | "json" => Comment::Line("//"),
        "python" | "bash" | "toml" | "yaml" => Comment::Line("#"),
        "sql" | "antt" => Comment::Line("--"),
        "html" | "markdown" => Comment::Block("<!--", "-->"),
        "css" => Comment::Block("/*", "*/"),
        _ => return None,
    })
}

/// Byte offset where each line starts (lines are split at `\n`; a `\r` stays in its line).
fn line_starts(text: &str) -> Vec<usize> {
    let mut v = vec![0];
    v.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    v
}

fn line_of(starts: &[usize], offset: usize) -> usize {
    starts.partition_point(|&s| s <= offset).saturating_sub(1)
}

/// The lines (first, last) a selection covers. A selection that ends at the very start of a
/// line does not include that line.
fn sel_lines(starts: &[usize], r: &Range<usize>) -> (usize, usize) {
    let first = line_of(starts, r.start);
    let mut last = line_of(starts, r.end);
    if r.end > r.start && last > first && starts[last] == r.end {
        last -= 1;
    }
    (first, last)
}

/// The touched lines as sorted, merged blocks of (first, last); adjacent blocks merge too.
fn blocks(starts: &[usize], sels: &[Sel]) -> Vec<(usize, usize)> {
    let mut b: Vec<(usize, usize)> = sels.iter().map(|(r, _)| sel_lines(starts, r)).collect();
    b.sort();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (f, l) in b {
        match out.last_mut() {
            Some(last) if f <= last.1 + 1 => last.1 = last.1.max(l),
            _ => out.push((f, l)),
        }
    }
    out
}

fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

/// The smallest edit turning `old` into `new`, with the given selections afterwards.
pub(crate) fn diff_edit(old: &str, new: &str, sels: Vec<Sel>) -> Edit {
    let mut pre = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(pre) || !new.is_char_boundary(pre) {
        pre -= 1;
    }
    let max_suf = old.len().min(new.len()) - pre;
    let mut suf = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(max_suf)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - suf) || !new.is_char_boundary(new.len() - suf) {
        suf -= 1;
    }
    Edit {
        range: pre..old.len() - suf,
        text: new[pre..new.len() - suf].to_string(),
        sels,
    }
}

/// Rebuilds the text from `lines` and moves every selection end with its line:
/// `map(old_line) -> new_line`. Columns past the end of the new line are clamped.
fn relayout(text: &str, sels: &[Sel], lines: &[String], map: impl Fn(usize) -> usize) -> Edit {
    let starts = line_starts(text);
    let new_text = lines.join("\n");
    let new_starts = line_starts(&new_text);
    let place = |off: usize| {
        let line = line_of(&starts, off);
        let col = off - starts[line];
        let nl = map(line).min(new_starts.len() - 1);
        let len = lines.get(nl).map_or(0, |l| l.len());
        let mut col = col.min(len);
        while !lines[nl].is_char_boundary(col) {
            col -= 1;
        }
        new_starts[nl] + col
    };
    let sels = sels
        .iter()
        .map(|(r, rev)| (place(r.start)..place(r.end), *rev))
        .collect();
    diff_edit(text, &new_text, sels)
}

/// Moves the selected lines one line up (`up`) or down. `None` at the top or bottom.
pub(crate) fn move_lines(text: &str, sels: &[Sel], up: bool) -> Option<Edit> {
    let starts = line_starts(text);
    let mut lines: Vec<String> = split_lines(text).into_iter().map(String::from).collect();
    let bl = blocks(&starts, sels);
    let n = lines.len();
    if (up && bl.first()?.0 == 0) || (!up && bl.last()?.1 + 1 >= n) {
        return None;
    }
    // Where each old line ends up.
    let mut to: Vec<usize> = (0..n).collect();
    if up {
        for &(f, l) in &bl {
            let above = lines.remove(f - 1);
            lines.insert(l, above);
            to[f - 1] = l;
            for (i, t) in to.iter_mut().enumerate().take(l + 1).skip(f) {
                *t = i - 1;
            }
        }
    } else {
        for &(f, l) in bl.iter().rev() {
            let below = lines.remove(l + 1);
            lines.insert(f, below);
            to[l + 1] = f;
            for (i, t) in to.iter_mut().enumerate().take(l + 1).skip(f) {
                *t = i + 1;
            }
        }
    }
    Some(relayout(text, sels, &lines, |l| to[l]))
}

/// Copies the selected lines below them (`down`) or above them; the selections follow the
/// copy when going down, as in VS Code.
pub(crate) fn duplicate_lines(text: &str, sels: &[Sel], down: bool) -> Edit {
    let starts = line_starts(text);
    let old: Vec<&str> = split_lines(text);
    let bl = blocks(&starts, sels);
    let mut lines = Vec::with_capacity(old.len() + 8);
    let mut to = vec![0; old.len()];
    let mut bi = 0;
    let mut i = 0;
    while i < old.len() {
        if let Some(&(f, l)) = bl.get(bi).filter(|b| b.0 == i) {
            let base = lines.len();
            let size = l - f + 1;
            for _ in 0..2 {
                lines.extend(old[f..=l].iter().map(|l| l.to_string()));
            }
            for (k, t) in to.iter_mut().enumerate().take(l + 1).skip(f) {
                *t = base + (k - f) + if down { size } else { 0 };
            }
            bi += 1;
            i = l + 1;
        } else {
            to[i] = lines.len();
            lines.push(old[i].to_string());
            i += 1;
        }
    }
    relayout(text, sels, &lines, |l| to[l])
}

/// Deletes the selected lines; carets land on the line that took their place.
pub(crate) fn delete_lines(text: &str, sels: &[Sel]) -> Edit {
    let starts = line_starts(text);
    let old: Vec<&str> = split_lines(text);
    let bl = blocks(&starts, sels);
    let mut lines: Vec<String> = Vec::new();
    let mut to = vec![0; old.len()];
    let mut bi = 0;
    for (i, line) in old.iter().enumerate() {
        if bl.get(bi).is_some_and(|b| i > b.1) {
            bi += 1;
        }
        if bl.get(bi).is_some_and(|b| b.0 <= i && i <= b.1) {
            to[i] = lines.len();
        } else {
            to[i] = lines.len();
            lines.push(line.to_string());
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    // Deleted lines' carets go to column 0 of the next line.
    let deleted = |l: usize| bl.iter().any(|b| b.0 <= l && l <= b.1);
    let new_text = lines.join("\n");
    let new_starts = line_starts(&new_text);
    let sels: Vec<Sel> = sels
        .iter()
        .map(|(r, _)| {
            let l = line_of(&starts, r.start);
            let at = if deleted(l) {
                new_starts[to[l].min(new_starts.len() - 1)]
            } else {
                let nl = to[l];
                new_starts[nl] + (r.start - starts[l]).min(lines[nl].len())
            };
            (at..at, false)
        })
        .collect();
    diff_edit(text, &new_text, sels)
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Comments the selected lines out, or back in when every non-blank one is commented.
pub(crate) fn toggle_comment(text: &str, sels: &[Sel], style: Comment) -> Option<Edit> {
    let starts = line_starts(text);
    let old: Vec<&str> = split_lines(text);
    let chosen: Vec<usize> = blocks(&starts, sels)
        .into_iter()
        .flat_map(|(f, l)| f..=l)
        .filter(|&i| !old[i].trim().is_empty())
        .collect();
    if chosen.is_empty() {
        return None;
    }
    let (open, close) = match style {
        Comment::Line(p) => (p, ""),
        Comment::Block(o, c) => (o, c),
    };
    let body = |l: &str| l.trim_end_matches('\r').to_string();
    let commented = |l: &str| {
        let b = body(l);
        let t = b.trim_start_matches([' ', '\t']);
        t.starts_with(open) && t.trim_end().ends_with(close)
    };
    let remove = chosen.iter().all(|&i| commented(old[i]));
    let min_indent = chosen.iter().map(|&i| indent_of(old[i])).min().unwrap_or(0);
    // Per line: (column of the change, bytes removed there, bytes inserted there).
    let mut shifts: Vec<Option<(usize, isize)>> = vec![None; old.len()];
    let mut lines: Vec<String> = old.iter().map(|l| l.to_string()).collect();
    for &i in &chosen {
        let line = old[i];
        let cr = if line.ends_with('\r') { "\r" } else { "" };
        let b = body(line);
        if remove {
            let ind = indent_of(&b);
            let mut rest = &b[ind + open.len()..];
            let mut cut = open.len();
            if rest.starts_with(' ') {
                rest = &rest[1..];
                cut += 1;
            }
            let mut rest = rest.trim_end().to_string();
            if !close.is_empty() {
                rest.truncate(rest.len() - close.len());
                let t = rest.trim_end().len();
                rest.truncate(t);
            }
            lines[i] = format!("{}{rest}{cr}", &b[..ind]);
            shifts[i] = Some((ind, -(cut as isize)));
        } else {
            let tail = if close.is_empty() {
                String::new()
            } else {
                format!(" {close}")
            };
            let add = format!("{open} ");
            lines[i] = format!("{}{add}{}{tail}{cr}", &b[..min_indent], &b[min_indent..]);
            shifts[i] = Some((min_indent, add.len() as isize));
        }
    }
    let new_text = lines.join("\n");
    let new_starts = line_starts(&new_text);
    let place = |off: usize| {
        let l = line_of(&starts, off);
        let col = off - starts[l];
        let col = match shifts[l] {
            Some((at, d)) if col >= at => (col as isize + d).max(at as isize) as usize,
            _ => col,
        };
        new_starts[l] + col.min(lines[l].len())
    };
    let sels = sels
        .iter()
        .map(|(r, rev)| (place(r.start)..place(r.end), *rev))
        .collect();
    Some(diff_edit(text, &new_text, sels))
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The word around `offset`, if the caret touches one.
pub(crate) fn word_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let offset = offset.min(text.len());
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(offset, |(i, _)| i);
    let end = offset
        + text[offset..]
            .char_indices()
            .find(|(_, c)| !is_word(*c))
            .map_or(text.len() - offset, |(i, _)| i);
    (start < end).then_some(start..end)
}

/// Ctrl+D: with a bare caret, selects the word under it; otherwise the next occurrence of
/// the selected text after the last selection (wrapping), that is not already selected.
/// Returns the selections to set, or `None` when there is nothing more to add.
pub(crate) fn select_next(text: &str, sels: &[Sel]) -> Option<Vec<Sel>> {
    let (first, _) = sels.first()?;
    if sels.len() == 1 && first.is_empty() {
        let w = word_at(text, first.start)?;
        return Some(vec![(w, false)]);
    }
    let needle = &text[first.clone()];
    if needle.is_empty() {
        return None;
    }
    let after = sels.iter().map(|(r, _)| r.end).max()?;
    let taken = |s: usize| sels.iter().any(|(r, _)| r.start == s);
    let found = text[after..]
        .match_indices(needle)
        .map(|(i, _)| i + after)
        .chain(text[..after].match_indices(needle).map(|(i, _)| i))
        .find(|&s| !taken(s))?;
    let mut out = sels.to_vec();
    out.push((found..found + needle.len(), false));
    Some(out)
}

/// Ctrl+Shift+L: every occurrence of the selected text (or of the word under the caret).
pub(crate) fn select_all_matches(text: &str, sels: &[Sel]) -> Option<Vec<Sel>> {
    let (first, _) = sels.first()?;
    let range = if first.is_empty() {
        word_at(text, first.start)?
    } else {
        first.clone()
    };
    let needle = &text[range.clone()];
    let mut out: Vec<Sel> = vec![(range.clone(), false)];
    out.extend(
        text.match_indices(needle)
            .map(|(i, _)| (i..i + needle.len(), false))
            .filter(|(r, _)| *r != range),
    );
    Some(out)
}

/// Parses "line" or "line:column" (1-based) from Go to line. Returns 0-based values.
pub(crate) fn parse_line_col(s: &str) -> Option<(u32, u32)> {
    let s = s.trim().trim_start_matches(':');
    let (l, c) = match s.split_once([':', ',']) {
        Some((l, c)) => (l.trim(), c.trim()),
        None => (s, ""),
    };
    let line: u32 = l.parse().ok().filter(|n| *n > 0)?;
    let col: u32 = if c.is_empty() {
        1
    } else {
        c.parse().ok().filter(|n| *n > 0)?
    };
    Some((line - 1, col - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, e: &Edit) -> String {
        format!(
            "{}{}{}",
            &text[..e.range.start],
            e.text,
            &text[e.range.end..]
        )
    }
    fn caret(at: usize) -> Vec<Sel> {
        vec![(at..at, false)]
    }

    #[core::prelude::v1::test]
    fn moves_lines_and_carets() {
        let t = "a\nbb\nc";
        let e = move_lines(t, &caret(3), true).unwrap();
        assert_eq!(apply(t, &e), "bb\na\nc");
        assert_eq!(e.sels, caret(1));
        let e = move_lines(t, &caret(3), false).unwrap();
        assert_eq!(apply(t, &e), "a\nc\nbb");
        assert_eq!(e.sels, caret(5));
        assert!(move_lines(t, &caret(0), true).is_none());
        assert!(move_lines(t, &caret(6), false).is_none());
        // A block of two lines selected, moved down past one line.
        let t = "1\n2\n3\n4";
        let e = move_lines(t, &[(0..3, false)], false).unwrap();
        assert_eq!(apply(t, &e), "3\n1\n2\n4");
        assert_eq!(e.sels, vec![(2..5, false)]);
    }

    #[core::prelude::v1::test]
    fn moves_separate_blocks_each_on_their_own() {
        let t = "a\nb\nc\nd\ne";
        let sels = vec![(2..2, false), (6..6, false)];
        let e = move_lines(t, &sels, true).unwrap();
        assert_eq!(apply(t, &e), "b\na\nd\nc\ne");
    }

    #[core::prelude::v1::test]
    fn duplicates_down_and_up() {
        let t = "x\ny\n";
        let e = duplicate_lines(t, &caret(1), true);
        assert_eq!(apply(t, &e), "x\nx\ny\n");
        assert_eq!(e.sels, caret(3));
        let e = duplicate_lines(t, &caret(1), false);
        assert_eq!(apply(t, &e), "x\nx\ny\n");
        assert_eq!(e.sels, caret(1));
    }

    #[core::prelude::v1::test]
    fn deletes_lines() {
        let t = "one\ntwo\nthree";
        let e = delete_lines(t, &caret(5));
        assert_eq!(apply(t, &e), "one\nthree");
        assert_eq!(e.sels, caret(4));
        let e = delete_lines("only", &caret(2));
        assert_eq!(apply("only", &e), "");
        let e = delete_lines(t, &[(0..8, false)]);
        assert_eq!(apply(t, &e), "three");
    }

    #[core::prelude::v1::test]
    fn toggles_line_comments_at_the_common_indent() {
        let t = "fn a() {\n    x;\n\n        y;\n}";
        let sels = vec![(9..t.len() - 2, false)];
        let e = toggle_comment(t, &sels, Comment::Line("//")).unwrap();
        let on = apply(t, &e);
        assert_eq!(on, "fn a() {\n    // x;\n\n    //     y;\n}");
        let e = toggle_comment(&on, &e.sels, Comment::Line("//")).unwrap();
        assert_eq!(apply(&on, &e), t);
    }

    #[core::prelude::v1::test]
    fn caret_stays_on_its_character_when_commenting() {
        let t = "  let x;";
        let e = toggle_comment(t, &caret(6), Comment::Line("#")).unwrap();
        assert_eq!(apply(t, &e), "  # let x;");
        assert_eq!(e.sels, caret(8));
    }

    #[core::prelude::v1::test]
    fn block_comments_wrap_each_line_and_keep_crlf() {
        let t = "a {}\r\nb {}\r\n";
        let e = toggle_comment(t, &[(0..8, false)], Comment::Block("/*", "*/")).unwrap();
        let on = apply(t, &e);
        assert_eq!(on, "/* a {} */\r\n/* b {} */\r\n");
        let e =
            toggle_comment(&on, &[(0..on.len() - 2, false)], Comment::Block("/*", "*/")).unwrap();
        assert_eq!(apply(&on, &e), t);
    }

    #[core::prelude::v1::test]
    fn select_next_picks_the_word_then_its_matches() {
        let t = "foo bar foo foo";
        let s = select_next(t, &caret(1)).unwrap();
        assert_eq!(s, vec![(0..3, false)]);
        let s = select_next(t, &s).unwrap();
        assert_eq!(s[1].0, 8..11);
        let s = select_next(t, &s).unwrap();
        assert_eq!(s[2].0, 12..15);
        assert!(select_next(t, &s).is_none());
        assert_eq!(select_all_matches(t, &caret(13)).unwrap().len(), 3);
    }

    #[core::prelude::v1::test]
    fn word_at_handles_unicode_and_edges() {
        assert_eq!(word_at("äb c", 0), Some(0..3));
        assert_eq!(word_at("ab c", 2), Some(0..2));
        assert_eq!(word_at("  ", 1), None);
    }

    #[core::prelude::v1::test]
    fn parses_go_to_line_input() {
        assert_eq!(parse_line_col("12"), Some((11, 0)));
        assert_eq!(parse_line_col(":3:5"), Some((2, 4)));
        assert_eq!(parse_line_col("0"), None);
        assert_eq!(parse_line_col("x"), None);
    }

    #[core::prelude::v1::test]
    fn diff_edit_is_minimal() {
        let e = diff_edit("abcXdef", "abcYYdef", vec![]);
        assert_eq!((e.range, e.text.as_str()), (3..4, "YY"));
        let e = diff_edit("aé", "aè", vec![]);
        assert_eq!(e.range, 1..3);
    }
}
