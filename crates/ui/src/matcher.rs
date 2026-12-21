//! What project search looks for: plain text or a regular expression, optionally matching
//! case and whole words. Works on one line at a time, so search and replace always agree.
//! UI-free so it can be tested.

use regex::{Regex, RegexBuilder};
use std::ops::Range;

/// The switches next to the search box.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

/// A search text ready to be used.
#[derive(Debug, Clone)]
pub struct Matcher {
    re: Regex,
    /// The replacement may refer to groups (`$1`).
    groups: bool,
}

impl Matcher {
    /// Fails with a message for the user when the regular expression is not valid.
    pub fn new(query: &str, opts: Options) -> Result<Self, String> {
        if query.is_empty() {
            return Err("Type what to search for first.".into());
        }
        let mut pattern = if opts.regex {
            // Checked alone first, so an error shows the user's own text.
            Regex::new(query).map_err(|e| describe(&e))?;
            format!("(?:{query})")
        } else {
            regex::escape(query)
        };
        if opts.word {
            // Half boundaries: they also work when the text starts or ends with a symbol.
            pattern = format!(r"\b{{start-half}}{pattern}\b{{end-half}}");
        }
        RegexBuilder::new(&pattern)
            .case_insensitive(!opts.case)
            .build()
            .map(|re| Self {
                re,
                groups: opts.regex,
            })
            .map_err(|e| describe(&e))
    }

    /// Where `line` matches, left to right. Empty matches (`x*` on "abc") do not count.
    pub fn ranges(&self, line: &str) -> Vec<Range<usize>> {
        self.re
            .find_iter(line)
            .map(|m| m.range())
            .filter(|r| !r.is_empty())
            .collect()
    }

    pub fn is_match(&self, line: &str) -> bool {
        self.re.find_iter(line).any(|m| !m.is_empty())
    }

    /// Replaces every match in `text`, line by line. `None` when there is none. The
    /// replacement is literal text, except that a regular expression's groups can be used
    /// in it (`$1`, `${name}`; `$$` is a dollar sign).
    pub fn replace(&self, text: &str, replacement: &str) -> Option<(String, usize)> {
        let mut out = String::with_capacity(text.len());
        let mut count = 0;
        for line in text.split_inclusive('\n') {
            let body = line.strip_suffix('\n').unwrap_or(line);
            let body = body.strip_suffix('\r').unwrap_or(body);
            let mut last = 0;
            for caps in self.re.captures_iter(body) {
                let m = caps.get_match();
                if m.is_empty() {
                    continue;
                }
                out.push_str(&body[last..m.start()]);
                if self.groups {
                    caps.expand(replacement, &mut out);
                } else {
                    out.push_str(replacement);
                }
                last = m.end();
                count += 1;
            }
            out.push_str(&line[last..]);
        }
        (count > 0).then_some((out, count))
    }
}

/// The last line of a regex error is the reason; the lines before it draw the pattern.
fn describe(e: &regex::Error) -> String {
    let text = e.to_string();
    let reason = text.lines().last().unwrap_or_default().trim();
    let reason = reason.strip_prefix("error: ").unwrap_or(reason);
    format!("Not a valid regular expression: {reason}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(q: &str, case: bool, word: bool, regex: bool) -> Matcher {
        Matcher::new(q, Options { case, word, regex }).unwrap()
    }

    fn one(start: usize, end: usize) -> Vec<Range<usize>> {
        std::iter::once(start..end).collect()
    }

    #[core::prelude::v1::test]
    fn plain_text_ignores_case_and_is_literal() {
        assert_eq!(
            m("foo", false, false, false).ranges("Foo foo"),
            [0..3, 4..7]
        );
        assert_eq!(
            m("a.b(", false, false, false).ranges("axb( A.B("),
            one(5, 9)
        );
        let r = m("ÄRGER", false, false, false).ranges("Ärger ärger");
        assert_eq!(r.len(), 2);
        assert_eq!(m("foo", true, false, false).ranges("Foo foo"), one(4, 7));
    }

    #[core::prelude::v1::test]
    fn whole_words() {
        let w = m("id", false, true, false);
        assert_eq!(w.ranges("id width id_x (ID)"), [0..2, 15..17]);
        // Text that begins or ends with a symbol still works.
        assert_eq!(m("$x", false, true, false).ranges("a $x $xy"), one(2, 4));
        // The whole alternation is bounded, not just its ends.
        assert_eq!(m("a|b", false, true, true).ranges("ab a b"), [3..4, 5..6]);
    }

    #[core::prelude::v1::test]
    fn regular_expressions() {
        assert_eq!(m(r"\d+", false, false, true).ranges("a12 b3"), [1..3, 5..6]);
        assert!(m("^b", false, false, true).ranges("ab").is_empty());
        // Empty matches are skipped.
        assert_eq!(m("x*", false, false, true).ranges("axxb"), one(1, 3));
        assert!(!m("x*", false, false, true).is_match("abc"));
        let e = Matcher::new(
            "a(b",
            Options {
                regex: true,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(e, "Not a valid regular expression: unclosed group.");
        assert!(Matcher::new("", Options::default()).is_err());
    }

    #[core::prelude::v1::test]
    fn replaces_literally_or_with_groups() {
        let plain = m("foo", false, false, false);
        assert_eq!(
            plain.replace("Foo\r\nfoo bar\n", "$1"),
            Some(("$1\r\n$1 bar\n".into(), 2))
        );
        assert_eq!(plain.replace("nothing", "x"), None);
        let re = m(r"(\w+)=(\w+)$", false, false, true);
        assert_eq!(
            re.replace("a=1\r\nb=2", "$2=${1}"),
            Some(("1=a\r\n2=b".into(), 2))
        );
        // A pattern that could match a line break never joins lines.
        assert_eq!(
            m(r"\s+", false, false, true).replace("a  b\n\nc ", "_"),
            Some(("a_b\n\nc_".into(), 2))
        );
        assert_eq!(
            m("x*", false, false, true).replace("axb", "-"),
            Some(("a-b".into(), 1))
        );
    }
}
