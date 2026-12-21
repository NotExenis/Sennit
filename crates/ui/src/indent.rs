//! How a file is indented: from the project's `.editorconfig` files, else worked out from
//! the text itself. UI-free so it can be tested.
//!
//! Of `.editorconfig` this reads `indent_style`, `indent_size`, `tab_width`,
//! `trim_trailing_whitespace` and `insert_final_newline`. Numeric ranges in section names
//! (`{1..9}`) are not supported; such a section never matches.

use globset::GlobBuilder;
use std::path::Path;

/// What is known about a file's style; `None` means the user's settings decide.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FileStyle {
    /// Indented with tab characters.
    pub tabs: Option<bool>,
    /// Columns per indent level.
    pub width: Option<usize>,
    pub trim: Option<bool>,
    pub final_newline: Option<bool>,
}

/// Lines looked at when working out the indentation.
const DETECT_LINES: usize = 10_000;
/// `.editorconfig` files larger than this are ignored.
const CONFIG_MAX_BYTES: u64 = 256 * 1024;

impl FileStyle {
    /// The style of a local file. Reads the `.editorconfig` files above it (blocking).
    pub fn of(path: &Path, text: &str) -> Self {
        from_editorconfig(path).or_detected(detect(text))
    }

    /// Fills in the indentation `.editorconfig` left open with what the text shows. A
    /// detected width only counts for the kind of indentation it was seen with.
    pub fn or_detected(self, seen: FileStyle) -> Self {
        let tabs = self.tabs.or(seen.tabs);
        let width = self.width.or(seen
            .width
            .filter(|_| tabs == seen.tabs && tabs == Some(false)));
        Self {
            tabs,
            width,
            ..self
        }
    }
}

/// Works out the indentation from the text: tabs or spaces by which starts more lines, and
/// for spaces the step by which indentation most often grows from one line to the next.
pub fn detect(text: &str) -> FileStyle {
    let (mut tabbed, mut spaced) = (0usize, 0usize);
    let mut steps = [0usize; 9];
    let mut previous = 0usize;
    for line in text.lines().take(DETECT_LINES) {
        let body = line.trim_start_matches([' ', '\t']);
        if body.is_empty() {
            continue;
        }
        let lead = &line[..line.len() - body.len()];
        if lead.contains('\t') {
            tabbed += 1;
            // Mixed or tabbed lines say nothing about a width in spaces.
            previous = 0;
            continue;
        }
        let indent = lead.len();
        // " * text" inside a block comment is aligned, not indented.
        if body.starts_with('*') && indent % 2 == 1 {
            continue;
        }
        if indent > 1 {
            spaced += 1;
        }
        let step = indent.saturating_sub(previous);
        if matches!(step, 2 | 3 | 4 | 6 | 8) {
            steps[step] += 1;
        }
        previous = indent;
    }
    if tabbed == 0 && spaced == 0 {
        return FileStyle::default();
    }
    if tabbed > spaced {
        return FileStyle {
            tabs: Some(true),
            ..Default::default()
        };
    }
    // The smallest of equally common steps: deeper ones are usually continuation lines.
    let best = steps.iter().copied().max().unwrap_or(0);
    let width = steps.iter().position(|n| *n == best).filter(|_| best > 0);
    FileStyle {
        tabs: width.map(|_| false),
        width,
        ..Default::default()
    }
}

/// The properties the `.editorconfig` files above `path` give it. Closer files win, and
/// one with `root = true` ends the search.
pub fn from_editorconfig(path: &Path) -> FileStyle {
    let mut files = Vec::new();
    for dir in path.ancestors().skip(1) {
        let file = dir.join(".editorconfig");
        let small = std::fs::metadata(&file).is_ok_and(|m| m.len() <= CONFIG_MAX_BYTES);
        let Some(text) = small.then(|| std::fs::read_to_string(&file).ok()).flatten() else {
            continue;
        };
        let root = is_root(&text);
        files.push((dir.to_path_buf(), text));
        if root {
            break;
        }
    }
    let mut props = Props::default();
    for (dir, text) in files.iter().rev() {
        if let Ok(rel) = path.strip_prefix(dir) {
            props.apply(text, rel);
        }
    }
    props.style()
}

/// Raw property values, later ones replacing earlier ones.
#[derive(Default)]
struct Props {
    style: Option<String>,
    size: Option<String>,
    tab_width: Option<String>,
    trim: Option<String>,
    newline: Option<String>,
}

impl Props {
    fn apply(&mut self, text: &str, rel: &Path) {
        // Lines before the first section only hold `root`.
        let mut matches = false;
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                matches = section_matches(section, rel);
                continue;
            }
            if !matches {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            // A comment may follow the value.
            let value = value
                .split([' ', '\t'])
                .find(|w| !w.is_empty())
                .unwrap_or("")
                .to_ascii_lowercase();
            let slot = match key.trim().to_ascii_lowercase().as_str() {
                "indent_style" => &mut self.style,
                "indent_size" => &mut self.size,
                "tab_width" => &mut self.tab_width,
                "trim_trailing_whitespace" => &mut self.trim,
                "insert_final_newline" => &mut self.newline,
                _ => continue,
            };
            *slot = (value != "unset").then_some(value);
        }
    }

    fn style(&self) -> FileStyle {
        let number = |v: &Option<String>| {
            v.as_ref()
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|n| (1..=16).contains(n))
        };
        let flag = |v: &Option<String>| match v.as_deref() {
            Some("true") => Some(true),
            Some("false") => Some(false),
            _ => None,
        };
        let tabs = match self.style.as_deref() {
            Some("tab") => Some(true),
            Some("space") => Some(false),
            _ => None,
        };
        // A tab is drawn `tab_width` wide, which defaults to the indent size.
        let width = if tabs == Some(true) || self.size.as_deref() == Some("tab") {
            number(&self.tab_width).or(number(&self.size))
        } else {
            number(&self.size)
        };
        FileStyle {
            tabs,
            width,
            trim: flag(&self.trim),
            final_newline: flag(&self.newline),
        }
    }
}

fn is_root(text: &str) -> bool {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| l.split_once('='))
        .any(|(k, v)| {
            k.trim().eq_ignore_ascii_case("root") && v.trim().eq_ignore_ascii_case("true")
        })
}

/// Whether a section name covers a file (`rel` is relative to the `.editorconfig`). A name
/// without a slash matches in every folder below.
fn section_matches(section: &str, rel: &Path) -> bool {
    let glob = match section.strip_prefix('/') {
        Some(s) => s.to_string(),
        None if section.contains('/') => section.to_string(),
        None => format!("**/{section}"),
    };
    GlobBuilder::new(&glob)
        .literal_separator(true)
        .build()
        .is_ok_and(|g| g.compile_matcher().is_match(rel))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spaces(n: usize) -> FileStyle {
        FileStyle {
            tabs: Some(false),
            width: Some(n),
            ..Default::default()
        }
    }

    #[core::prelude::v1::test]
    fn detects_spaces_and_tabs() {
        assert_eq!(detect("a:\n  b:\n    c\n  d:\n    e\n"), spaces(2));
        assert_eq!(
            detect("fn a() {\n    if x {\n        y\n    }\n}\n"),
            spaces(4)
        );
        assert_eq!(detect("a {\n\tb\n\tc {\n\t\td\n").tabs, Some(true));
        assert_eq!(detect("a {\n\tb\n").width, None);
        // One stray line does not outvote the rest.
        assert_eq!(detect("a\n\tb\n\tc\n  odd\n\td\n").tabs, Some(true));
    }

    #[core::prelude::v1::test]
    fn unindented_text_says_nothing() {
        assert_eq!(detect(""), FileStyle::default());
        assert_eq!(detect("a\nb\n\nc\n"), FileStyle::default());
    }

    #[core::prelude::v1::test]
    fn comments_and_continuations_do_not_mislead() {
        let js = "/**\n * Hello\n * there\n */\nfunction a() {\n  if (x &&\n      y) {\n    b();\n  }\n  c();\n}\nfunction d() {\n  e();\n}\n";
        assert_eq!(detect(js), spaces(2));
    }

    #[core::prelude::v1::test]
    fn sections_match_like_editorconfig_says() {
        let m = |s: &str, p: &str| section_matches(s, Path::new(p));
        assert!(m("*", "src/a.rs"));
        assert!(m("*.rs", "src/deep/a.rs"));
        assert!(!m("*.rs", "a.rsx"));
        assert!(m("*.{js,ts}", "src/a.ts"));
        assert!(m("{package.json,*.yml}", "x/package.json"));
        assert!(m("Makefile", "sub/Makefile"));
        assert!(m("src/*.rs", "src/a.rs"));
        assert!(!m("src/*.rs", "src/deep/a.rs"));
        assert!(m("src/**.rs", "src/a.rs"));
        assert!(m("/top.md", "top.md"));
        assert!(!m("/top.md", "sub/top.md"));
        assert!(m("[ab].txt", "a.txt"));
        assert!(!m("[!ab].txt", "a.txt"));
    }

    fn props(text: &str, file: &str) -> FileStyle {
        let mut p = Props::default();
        p.apply(text, Path::new(file));
        p.style()
    }

    #[core::prelude::v1::test]
    fn reads_properties() {
        let text = "root = true\n\n[*]\nindent_style = space ; four\nindent_size = 4\ntrim_trailing_whitespace = true\ninsert_final_newline = TRUE\n\n[*.md]\ntrim_trailing_whitespace = false\n\n[Makefile]\nindent_style = tab\ntab_width = 8\n[*.lua]\nindent_size = unset\nindent_style=bogus\n";
        let rs = props(text, "a.rs");
        assert_eq!(
            rs,
            FileStyle {
                tabs: Some(false),
                width: Some(4),
                trim: Some(true),
                final_newline: Some(true),
            }
        );
        assert_eq!(props(text, "x/a.md").trim, Some(false));
        let make = props(text, "Makefile");
        assert_eq!((make.tabs, make.width), (Some(true), Some(8)));
        let lua = props(text, "a.lua");
        assert_eq!((lua.tabs, lua.width), (None, None));
        assert!(is_root(text));
        assert!(!is_root("[*]\nroot = true\n"));
    }

    #[core::prelude::v1::test]
    fn the_config_wins_over_what_the_text_shows() {
        let tabs = FileStyle {
            tabs: Some(true),
            width: Some(8),
            ..Default::default()
        };
        assert_eq!(tabs.or_detected(spaces(2)), tabs);
        // Tabs asked for without a width: a width seen with spaces does not apply.
        let no_width = FileStyle {
            tabs: Some(true),
            ..Default::default()
        };
        assert_eq!(no_width.or_detected(spaces(2)).width, None);
        assert_eq!(FileStyle::default().or_detected(spaces(2)), spaces(2));
    }

    #[core::prelude::v1::test]
    fn closer_files_win_and_root_stops() {
        let d = std::env::temp_dir().join(format!("claude-ide-test-ec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("proj/sub")).unwrap();
        std::fs::write(
            d.join(".editorconfig"),
            "[*]\ntab_width=3\nindent_style=tab\n",
        )
        .unwrap();
        std::fs::write(
            d.join("proj/.editorconfig"),
            "root=true\n[*]\nindent_size=2\ninsert_final_newline=true\n",
        )
        .unwrap();
        std::fs::write(d.join("proj/sub/.editorconfig"), "[*]\nindent_size=8\n").unwrap();
        let s = from_editorconfig(&d.join("proj/sub/a.c"));
        assert_eq!((s.tabs, s.width), (None, Some(8)));
        assert_eq!(s.final_newline, Some(true));
        assert_eq!(from_editorconfig(&d.join("proj/a.c")).width, Some(2));
        let _ = std::fs::remove_dir_all(&d);
    }
}
