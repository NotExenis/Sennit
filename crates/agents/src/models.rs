//! Model and effort choices offered for each CLI.

/// A model the user can pick.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub id: String,
    pub label: String,
}

/// Claude models: first the Claude Code aliases, which follow the newest model of each
/// family, then every model Anthropic lists as available (as of late December 2026). Any other
/// model id is accepted as well.
pub const CLAUDE_MODELS: &[(&str, &str)] = &[
    ("fable", "Fable (latest)"),
    ("opus", "Opus (latest)"),
    ("sonnet", "Sonnet (latest)"),
    ("haiku", "Haiku (latest)"),
    ("claude-fable-5-2", "Fable 5.2"),
    ("claude-fable-5-1", "Fable 5.1"),
    ("claude-fable-5", "Fable 5"),
    ("claude-opus-5-6", "Opus 5.6"),
    ("claude-opus-5-5", "Opus 5.5"),
    ("claude-opus-5", "Opus 5"),
    ("claude-opus-4-8", "Opus 4.8"),
    ("claude-opus-4-7", "Opus 4.7"),
    ("claude-opus-4-6", "Opus 4.6"),
    ("claude-opus-4-5-20251101", "Opus 4.5 (retires Jan 2027)"),
    ("claude-sonnet-5-6", "Sonnet 5.6"),
    ("claude-sonnet-5-5", "Sonnet 5.5"),
    ("claude-sonnet-5", "Sonnet 5"),
    ("claude-sonnet-4-6", "Sonnet 4.6"),
    ("claude-haiku-5-5", "Haiku 5.5"),
    ("claude-haiku-4-5-20251001", "Haiku 4.5"),
];

/// Codex models usable with a ChatGPT sign-in (as of December 2026). Which ones work
/// depends on the plan and the CLI version, so any other model id is accepted as well.
pub const CODEX_MODELS: &[(&str, &str)] = &[
    ("gpt-6.3-astra", "GPT-6.3 Astra"),
    ("gpt-6.2-sol", "GPT-6.2 Sol"),
    ("gpt-6.2-astra", "GPT-6.2 Astra"),
    ("gpt-6.1-sol", "GPT-6.1 Sol"),
    ("gpt-6.1-terra", "GPT-6.1 Terra"),
    ("gpt-6-astra", "GPT-6 Astra"),
    ("gpt-6-luna", "GPT-6 Luna"),
];

/// Effort levels of `claude --effort`.
pub const CLAUDE_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// Values of Codex's `model_reasoning_effort` setting. Which ones a model supports
/// varies; the CLI reports an unsupported one as an error.
pub const CODEX_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max", "ultra"];

/// A readable name for a Claude model id the CLI reported ("claude-opus-5-5" is "Opus 5.5").
/// Ids that are not in the list are returned as they are.
pub fn claude_model_name(id: &str) -> String {
    // The CLI marks the long-context variant as `<id>[1m]`.
    let base = id.split('[').next().unwrap_or(id);
    CLAUDE_MODELS
        .iter()
        .find(|(m, _)| *m == base)
        .map_or_else(|| id.to_owned(), |(_, label)| (*label).to_owned())
}

/// Whether `id` is safe to pass to a CLI as a model id or effort level: short, no
/// whitespace or quotes, and not starting with a dash (so it can never be read as a flag).
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 100
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-:/[]@".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_ids() {
        for id in [
            "opus",
            "claude-opus-5-5",
            "opus[1m]",
            "gpt-5.4-mini",
            "a/b:c@d",
        ] {
            assert!(is_valid_id(id), "{id}");
        }
        for id in [
            "",
            "-x",
            "--help",
            "a b",
            "a\"b",
            "a\nb",
            "x=y",
            &"a".repeat(101),
        ] {
            assert!(!is_valid_id(id), "{id:?}");
        }
    }

    #[test]
    fn names_reported_models() {
        assert_eq!(claude_model_name("claude-opus-5-6"), "Opus 5.6");
        assert_eq!(claude_model_name("claude-opus-5-5"), "Opus 5.5");
        assert_eq!(claude_model_name("claude-opus-5-5[1m]"), "Opus 5.5");
        assert_eq!(claude_model_name("claude-new-9"), "claude-new-9");
    }

    #[test]
    fn listed_choices_are_valid() {
        let ids = CLAUDE_MODELS.iter().chain(CODEX_MODELS).map(|(id, _)| *id);
        for id in ids
            .chain(CLAUDE_EFFORTS.iter().copied())
            .chain(CODEX_EFFORTS.iter().copied())
        {
            assert!(is_valid_id(id), "{id}");
        }
    }
}
