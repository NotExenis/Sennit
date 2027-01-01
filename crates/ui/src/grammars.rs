//! Highlighting for languages the UI library does not know: Blood, Rattle and its proof language AnTT.
use gpui_kit::component::highlighter::{LanguageConfig, LanguageRegistry};
use tree_sitter_language::LanguageFn;

extern "C" {
    fn tree_sitter_antt() -> *const ();
    fn tree_sitter_blood() -> *const ();
}

// SAFETY: the functions come from the generated parsers in `grammars/` and return a pointer to
// their static, never changing tables, which is what `LanguageFn` asks for.
const ANTT: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_antt) };
const BLOOD: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_blood) };

/// Rattle's own words, which Rust's grammar takes for names. Of two rules the first one wins.
const RATTLE_WORDS: &str = r#"
([(identifier) (type_identifier)] @keyword
 (#any-of? @keyword "requires" "ensures" "ghost"))
"#;

/// Adds the languages; to be called once, before the first editor opens.
pub fn register() {
    let registry = LanguageRegistry::singleton();
    // Rattle looks like Rust and has no grammar of its own yet. Contracts are not Rust: the
    // parser skips over what it cannot read there and goes on.
    if let Some(mut rattle) = registry.language("rust") {
        rattle.name = "rattle".into();
        rattle.highlights = format!("{RATTLE_WORDS}{}", rattle.highlights).into();
        registry.register("rattle", &rattle);
    }
    let highlights = include_str!("../grammars/antt/highlights.scm");
    let antt = LanguageConfig::new("antt", ANTT.into(), vec![], highlights, "", "");
    registry.register("antt", &antt);
    let highlights = include_str!("../grammars/blood/highlights.scm");
    let blood = LanguageConfig::new("blood", BLOOD.into(), vec![], highlights, "", "");
    registry.register("blood", &blood);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
    use gpui_kit::component::input::Rope;

    /// Whether every one of `words` (its first place in `text`) gets the color of `kind`.
    fn check(lang: &str, text: &str, kind: &str, words: &[&str]) {
        register();
        let theme = HighlightTheme::default_dark();
        let color = theme.style(kind).and_then(|s| s.color);
        assert!(color.is_some(), "no color for {kind}");
        let mut highlighter = SyntaxHighlighter::new(lang);
        highlighter.update(None, &Rope::from_str(text), None);
        let styles = highlighter.styles(&(0..text.len()), &*theme);
        for word in words {
            let at = text.find(word).unwrap();
            let style = styles.iter().find(|(r, _)| r.contains(&at));
            assert_eq!(style.and_then(|(_, s)| s.color), color, "{word}");
        }
    }

    #[core::prelude::v1::test]
    fn rattle_is_colored_around_contracts() {
        let text = "impl Even {\n    ghost Value = { ℕ };\n    #[total]\n    \
                    pub fn half(n: u8) -> u8\n        requires { n % 2 ≡ 0 }\n        \
                    ensures { result ≡ n / 2 }\n    {\n        let half = n / 2;\n        \
                    return half;\n    }\n}\n";
        let words = [
            "impl", "ghost", "pub", "requires", "ensures", "let", "return",
        ];
        check("rattle", text, "keyword", &words);
    }

    #[core::prelude::v1::test]
    fn antt_is_colored() {
        let text = "-- Two values\ndata Two : Type 0 where\n  one : Two\n  two : Two\n";
        check("antt", text, "comment", &["-- Two"]);
        check("antt", text, "keyword", &["data", "where"]);
        check("antt", text, "type", &["Two :"]);
    }

    #[core::prelude::v1::test]
    fn blood_is_colored() {
        let text = "namespace demo\n\n// Says hello\npub fn greet(name: str) -> str {\n    \
                    \"hello $name\"\n}\n\nfn r#type(n: u8) -> u8 { n }\n\n\
                    test \"greets\" {\n    assert greet(\"a\") == \"hello a\"\n}\n";
        check("blood", text, "comment", &["// Says"]);
        let words = ["namespace", "pub", "fn", "test \"", "assert"];
        check("blood", text, "keyword", &words);
        check(
            "blood",
            text,
            "function",
            &["greet(name", "r#type", "greet(\"a"],
        );
        check("blood", text, "type", &["str)", "u8"]);
        check("blood", text, "string", &["\"greets"]);
    }
}
