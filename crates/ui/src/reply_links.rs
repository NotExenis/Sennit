//! File paths in replies: which words are one, turning them into links, and which file a code
//! block is about.
use std::path::{Path, PathBuf};

/// What a link to a file starts with. Handled by the app, never opened by the system.
pub const SCHEME: &str = "sennit-file:";

/// Endings of files people talk about. Anything else (`self.items`, `v1.2`) is no path.
const ENDINGS: &[&str] = &[
    "antt",
    "astro",
    "bash",
    "bat",
    "blood",
    "c",
    "cc",
    "cfg",
    "cjs",
    "clj",
    "cmake",
    "conf",
    "cpp",
    "cs",
    "csproj",
    "css",
    "csv",
    "cts",
    "cxx",
    "dart",
    "diff",
    "editorconfig",
    "ejs",
    "elm",
    "env",
    "erl",
    "ex",
    "exs",
    "fish",
    "fs",
    "gd",
    "gitignore",
    "go",
    "gql",
    "gradle",
    "graphql",
    "h",
    "hbs",
    "hh",
    "hpp",
    "hrl",
    "hs",
    "htm",
    "html",
    "hxx",
    "ini",
    "ipynb",
    "java",
    "jl",
    "js",
    "json",
    "jsonc",
    "jsonl",
    "jsx",
    "kt",
    "kts",
    "less",
    "lock",
    "log",
    "lua",
    "m",
    "md",
    "mdx",
    "mjs",
    "ml",
    "mm",
    "mod",
    "mts",
    "nim",
    "nix",
    "patch",
    "php",
    "pl",
    "png",
    "prisma",
    "properties",
    "proto",
    "ps1",
    "py",
    "pyi",
    "r",
    "rb",
    "rs",
    "rst",
    "rt",
    "sass",
    "scala",
    "scss",
    "sh",
    "sln",
    "sol",
    "sql",
    "sum",
    "svelte",
    "svg",
    "swift",
    "tcl",
    "tex",
    "tf",
    "toml",
    "ts",
    "tsv",
    "tsx",
    "txt",
    "uproject",
    "vb",
    "vue",
    "wgsl",
    "xml",
    "yaml",
    "yml",
    "zig",
    "zsh",
];
const NAMES: &[&str] = &[
    "Makefile",
    "Dockerfile",
    "Justfile",
    "Gemfile",
    "Rakefile",
    "LICENSE",
];
const DOMAINS: &[&str] = &["com", "org", "net", "io", "dev", "app", "ai"];

/// A file, and a line in it (counted from 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub path: String,
    pub line: Option<usize>,
}

/// The number `s` starts with, if what follows can end a line number (`42`, `42:7`, `42-50`).
fn line_number(s: &str) -> Option<usize> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let rest_ok = s[end..]
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, ':' | '-' | 'L' | 'C' | '–'));
    s[..end].parse().ok().filter(|n| *n > 0 && rest_ok)
}

/// Reads `src/main.rs`, `src/main.rs:42`, `src/main.rs:42:7` or `src/main.rs#L42`.
pub fn place(word: &str) -> Option<Place> {
    let (path, line) = if let Some((path, line)) = word.split_once("#L") {
        (path, Some(line_number(line)?))
    } else {
        // The colon of a drive (`C:\x.rs`) is part of the path.
        let from = match word.as_bytes() {
            [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic() => 2,
            _ => 0,
        };
        match word[from..].find(':').map(|i| i + from) {
            Some(i) => (&word[..i], Some(line_number(&word[i + 1..])?)),
            None => (word, None),
        }
    };
    let fits = |(i, c): (usize, char)| {
        c.is_alphanumeric()
            || matches!(c, '/' | '\\' | '.' | '_' | '-' | '+' | '@' | '~' | '$')
            || matches!(c, '[' | ']' | '(' | ')') && i > 0
            || (c == ':' && i == 1)
    };
    if path.is_empty() || !path.char_indices().all(fits) || path.contains("//") {
        return None;
    }
    let name = path.rsplit(['/', '\\']).next()?;
    let known = NAMES.contains(&name)
        || name.rsplit_once('.').is_some_and(|(stem, end)| {
            let end = end.to_ascii_lowercase();
            // `.env` and `.gitignore` are whole names; `.rs` alone is an ending.
            let whole = matches!(end.as_str(), "env" | "gitignore" | "editorconfig");
            ENDINGS.contains(&end.as_str()) && (!stem.is_empty() || whole)
        });
    let first = path.split(['/', '\\']).next().unwrap_or("");
    let site = first != path
        && first
            .rsplit_once('.')
            .is_some_and(|(stem, end)| !stem.is_empty() && DOMAINS.contains(&end));
    (known && !site).then(|| Place {
        path: path.to_string(),
        line,
    })
}

/// The file a clicked link means: one of ours, or a relative link the agent wrote itself.
/// `None` for web addresses and the like.
pub fn linked_place(url: &str) -> Option<Place> {
    if let Some(ours) = url.strip_prefix(SCHEME) {
        return place(ours);
    }
    let decoded = url.replace("%20", " ");
    let bare = decoded.strip_prefix("file://").unwrap_or(&decoded);
    if bare.contains("://") || bare.starts_with("mailto:") || bare.starts_with('#') {
        return None;
    }
    place(bare)
}

fn link(label: &str, target: &str) -> String {
    format!("[{label}](<{SCHEME}{target}>)")
}

/// One word of plain text: linked when it is a path with a folder or a line, which prose is not.
fn word_linked(word: &str) -> Option<String> {
    let start = word.find(|c: char| !matches!(c, '(' | '"' | '\'' | '*' | '_' | '['))?;
    let core = &word[start..];
    let end = core.trim_end_matches([')', '"', '\'', '*', ',', '.', ';', ':', '!', '?', ']']);
    let found = place(end)?;
    let telling = found.line.is_some() || end.contains(['/', '\\']);
    // Brackets in the label would end the link early.
    (telling && !end.contains(['[', ']', '\\']))
        .then(|| format!("{}{}{}", &word[..start], link(end, end), &core[end.len()..]))
}

fn line_linked(line: &str, out: &mut String) {
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        if c == '`' {
            let ticks = rest.len() - rest.trim_start_matches('`').len();
            let fence = &rest[..ticks];
            // A closing run of exactly as many backticks.
            let mut at = ticks;
            let close = loop {
                let Some(i) = rest[at..].find('`').map(|i| i + at) else {
                    break None;
                };
                let run = rest[i..].len() - rest[i..].trim_start_matches('`').len();
                if run == ticks {
                    break Some(i);
                }
                at = i + run;
            };
            let Some(close) = close else {
                out.push_str(fence);
                rest = &rest[ticks..];
                continue;
            };
            let whole = &rest[..close + ticks];
            let code = rest[ticks..close].trim();
            match place(code) {
                Some(_) => out.push_str(&link(whole, code)),
                None => out.push_str(whole),
            }
            rest = &rest[close + ticks..];
        } else if c == '[' && rest.find("](").is_some_and(|i| !rest[1..i].contains('[')) {
            // A link already.
            let i = rest.find("](").unwrap_or(0);
            let end = rest[i..].find(')').map_or(rest.len(), |e| i + e + 1);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        } else if c == '<' {
            let end = rest.find('>').map_or(1, |e| e + 1);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        } else if c.is_whitespace() {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        } else {
            let end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '`' | '<'))
                .unwrap_or(rest.len());
            let word = &rest[..end];
            // A link can start inside a word: `(see [x](y))`.
            if let Some(i) = word
                .find('[')
                .filter(|i| *i > 0 && rest[*i..].contains("]("))
            {
                out.push_str(&word[..i]);
                rest = &rest[i..];
                continue;
            }
            match word_linked(word) {
                Some(linked) => out.push_str(&linked),
                None => out.push_str(word),
            }
            rest = &rest[end..];
        }
    }
}

/// The run of backticks or tildes that opens or closes a code block on this line.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let line = line.trim_start().trim_start_matches("> ");
    let c = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = line.trim_start_matches(c);
    let n = line.len() - rest.len();
    (n >= 3 && !(c == '`' && rest.contains('`'))).then_some((c, n, rest.trim()))
}

/// `markdown` with the file paths in it as links. Code blocks stay as they are.
pub fn linkify(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len() + 64);
    let mut open: Option<(char, usize)> = None;
    let mut in_list = false;
    for line in markdown.split_inclusive('\n') {
        match (open, fence(line)) {
            (Some((c, n)), Some((c2, n2, ""))) if c == c2 && n2 >= n => open = None,
            (None, Some((c, n, _))) => open = Some((c, n)),
            (None, None) => {
                let text = line.trim_start();
                let indented = line.len() - text.len();
                let marker = text.starts_with(['-', '*', '+'])
                    || text.starts_with(|c: char| c.is_ascii_digit());
                if marker {
                    in_list = true;
                } else if indented == 0 && !text.is_empty() {
                    in_list = false;
                }
                // Four spaces outside a list are a code block too.
                let code = !in_list && (indented >= 4 || line.starts_with('\t'));
                if !code {
                    line_linked(line, &mut out);
                    continue;
                }
            }
            _ => {}
        }
        out.push_str(line);
    }
    out
}

/// The files a text links to once it went through [`linkify`], in order, each place once.
pub fn places(markdown: &str) -> Vec<Place> {
    let linked = linkify(markdown);
    let mut found: Vec<Place> = Vec::new();
    for rest in linked.split(&format!("](<{SCHEME}")).skip(1) {
        let target = rest.split('>').next().and_then(place);
        found.extend(target.filter(|p| !found.contains(p)));
    }
    found
}

/// The code blocks of a text: the language, in lower case, and the code.
pub fn blocks(markdown: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    // The fence that opened it, how far that is indented, its language and lines.
    let mut open: Option<(char, usize, usize, String, Vec<&str>)> = None;
    for line in markdown.lines() {
        if let Some((c, n, indent, _, lines)) = &mut open {
            let ends = matches!(fence(line), Some((c2, n2, "")) if c2 == *c && n2 >= *n);
            if !ends {
                let blank = line.len() - line.trim_start_matches(' ').len();
                lines.push(&line[blank.min(*indent)..]);
                continue;
            }
            found.extend(
                open.take()
                    .map(|(.., lang, lines)| (lang, lines.join("\n"))),
            );
        } else if let Some((c, n, info)) = fence(line) {
            let lang = info.split([' ', ':', '{']).next().unwrap_or_default();
            let indent = line.len() - line.trim_start_matches(' ').len();
            open = Some((c, n, indent, lang.to_lowercase(), Vec::new()));
        }
    }
    found
}

/// The files the code block `code` of a reply can belong to, likeliest first: the one beside
/// the language or in a comment on the first line, else those named before it, nearest first.
pub fn files_of_block(markdown: &str, code: &str) -> Vec<String> {
    let mut named: Vec<String> = Vec::new();
    let mut block: Option<(char, usize, Option<String>, String)> = None;
    for line in markdown.lines() {
        if let Some((c, n, own, text)) = &mut block {
            let ends = matches!(fence(line), Some((c2, n2, "")) if c2 == *c && n2 >= *n);
            if !ends {
                text.push_str(line.trim_start());
                text.push('\n');
                continue;
            }
            // Compared without indentation, which a list takes off.
            let same = text.lines().map(str::trim).eq(code.lines().map(str::trim));
            if same {
                let comment = text.lines().next().and_then(|first| {
                    let word = first
                        .trim_start_matches(['/', '#', '-', '*', '<', '!', ';', ' '])
                        .trim_end_matches(['*', '/', '-', '>', ' ']);
                    (word.len() < first.trim().len())
                        .then(|| place(word))
                        .flatten()
                });
                if let Some(told) = own.take().or(comment.map(|p| p.path)) {
                    return vec![told];
                }
                named.reverse();
                return named;
            }
            block = None;
        } else if let Some((c, n, info)) = fence(line) {
            let own = info
                .split([' ', ':', '=', '"', '{', '}'])
                .find_map(place)
                .map(|p| p.path);
            block = Some((c, n, own, String::new()));
        } else {
            let words =
                line.split(|c: char| c.is_whitespace() || matches!(c, '`' | '*' | '(' | ')'));
            let paths =
                words.filter_map(|w| place(w.trim_matches([',', '.', ':', ';', '"', '\''])));
            for p in paths {
                named.retain(|n| *n != p.path);
                named.push(p.path);
            }
        }
    }
    Vec::new()
}

/// Where a path from a reply can be, best first: as it is written, then as the end of one of
/// the project's files (agents often leave out the first folders).
pub fn candidates(path: &str, folders: &[PathBuf], files: &[PathBuf]) -> Vec<PathBuf> {
    let asked = Path::new(path);
    if asked.is_absolute() {
        return vec![asked.to_path_buf()];
    }
    let asked = asked.strip_prefix(".").unwrap_or(asked);
    let mut found: Vec<PathBuf> = folders.iter().map(|f| f.join(asked)).collect();
    let mut ends: Vec<&PathBuf> = files.iter().filter(|f| f.ends_with(asked)).collect();
    ends.sort_by_key(|f| f.components().count());
    found.extend(ends.into_iter().cloned());
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(word: &str) -> Option<(String, Option<usize>)> {
        place(word).map(|p| (p.path, p.line))
    }

    #[test]
    fn lists_the_places_and_the_code_of_a_reply() {
        let text = "In src/a.rs:4 and `b.py`, again `src/a.rs:4`.\n\n- so:\n  ```Rust\n  fn a() {\n      1\n  }\n  ```\n\
                    ~~~\n```\nsrc/no.rs\n~~~\n```sh\nnever closed";
        let places: Vec<_> = places(text).into_iter().map(|p| (p.path, p.line)).collect();
        let place = |p: &str, l| (p.to_string(), l);
        assert_eq!(places, [place("src/a.rs", Some(4)), place("b.py", None)]);
        let block = |lang: &str, code: &str| (lang.to_string(), code.to_string());
        assert_eq!(
            blocks(text),
            [
                block("rust", "fn a() {\n    1\n}"),
                block("", "```\nsrc/no.rs")
            ]
        );
    }

    #[test]
    fn reads_paths_with_and_without_a_line() {
        let is = |w: &str, p: &str, l| assert_eq!(at(w), Some((p.to_string(), l)), "{w}");
        is("src/main.rs", "src/main.rs", None);
        is("src/main.rs:42", "src/main.rs", Some(42));
        is("src/main.rs:42:7", "src/main.rs", Some(42));
        is("src/main.rs:42-50", "src/main.rs", Some(42));
        is("src/main.rs#L42-L50", "src/main.rs", Some(42));
        is("C:\\w\\a.cs:3", "C:\\w\\a.cs", Some(3));
        is("Makefile", "Makefile", None);
        is(".gitignore", ".gitignore", None);
        is("app/[id]/page.tsx", "app/[id]/page.tsx", None);
    }

    #[test]
    fn leaves_what_is_no_path() {
        for w in [
            "self.items",
            "v1.2",
            "and/or",
            "foo()",
            "std::fs",
            "a.rs:x",
            "a.rs:0",
            "",
            ".rs",
            "https://x.com/a.html",
            "example.com/a.html",
            "main.rs hello",
            "http.go()",
        ] {
            assert_eq!(at(w), None, "{w}");
        }
    }

    #[test]
    fn links_paths_in_text_and_inline_code() {
        assert_eq!(
            linkify("See `src/a.rs:4`, src/b.rs and main.rs."),
            "See [`src/a.rs:4`](<sennit-file:src/a.rs:4>), \
             [src/b.rs](<sennit-file:src/b.rs>) and main.rs."
        );
        assert_eq!(
            linkify("(in lib.rs:9)\n"),
            "(in [lib.rs:9](<sennit-file:lib.rs:9>))\n"
        );
    }

    #[test]
    fn leaves_code_links_and_addresses() {
        for text in [
            "```rust\n// src/a.rs:4\n```\n",
            "~~~\nsrc/a.rs\n~~~",
            "text\n\n    src/a.rs:4\n",
            "[src/a.rs](src/a.rs#L4)",
            "(see [the `a.rs` file](x/a.rs))",
            "<https://a.b/c.html> https://a.b/c.html",
            "`` a`b.rs `` `open",
            "é `ü` ",
        ] {
            assert_eq!(linkify(text), text);
        }
        assert_eq!(
            linkify("- x\n    - `a.rs`\n"),
            "- x\n    - [`a.rs`](<sennit-file:a.rs>)\n"
        );
    }

    #[test]
    fn knows_links_to_files_from_web_links() {
        assert_eq!(
            linked_place("sennit-file:a.rs:3").and_then(|p| p.line),
            Some(3)
        );
        assert_eq!(linked_place("src/a.rs#L4").and_then(|p| p.line), Some(4));
        assert_eq!(
            linked_place("file:///w/a.rs").map(|p| p.path),
            Some("/w/a.rs".into())
        );
        assert_eq!(linked_place("https://a.b/c.html"), None);
        assert_eq!(linked_place("mailto:a@b.rs"), None);
    }

    #[test]
    fn finds_the_file_of_a_block() {
        let of = |md: &str, code: &str| files_of_block(md, code).into_iter().next();
        assert_eq!(
            of("In `src/a.rs`:\n```rust\nx\n```\n", "x"),
            Some("src/a.rs".into())
        );
        assert_eq!(
            of("In b.rs\n```rust:src/a.rs\nx\n```\n", "x"),
            Some("src/a.rs".into())
        );
        assert_eq!(
            of("```py\n# app/m.py\nx\n```\n", "# app/m.py\nx"),
            Some("app/m.py".into())
        );
        let two = "`a.rs`\n```\nx\n```\nthen **b.rs**:\n```\ny\n```";
        assert_eq!(of(two, "x"), Some("a.rs".into()));
        assert_eq!(of(two, "y"), Some("b.rs".into()));
        let all = files_of_block("`a.rs` and b.rs:2, a.rs\n```\nx\n```", "x");
        assert_eq!(all, ["a.rs", "b.rs"]);
        assert_eq!(of("hi\n```\nx\n```", "x"), None);
        assert_eq!(
            of("- `a.rs`\n  ```\n  f\n    x\n  ```", "f\n  x"),
            Some("a.rs".into())
        );
    }

    #[test]
    fn looks_in_the_folder_first_then_everywhere() {
        let files = [
            PathBuf::from("/w/crates/ui/src/a.rs"),
            PathBuf::from("/w/x/za.rs"),
        ];
        assert_eq!(
            candidates("src/a.rs", &["/w".into()], &files),
            [
                PathBuf::from("/w/src/a.rs"),
                PathBuf::from("/w/crates/ui/src/a.rs")
            ]
        );
    }
}
