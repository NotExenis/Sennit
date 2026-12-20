//! Which language server to run for a language. Only servers already installed on the
//! machine are used; nothing is downloaded.
use std::path::PathBuf;

/// A server to start: its program (resolved on `PATH`) and arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerSpec {
    /// The program name, also shown to the user.
    pub name: &'static str,
    pub program: PathBuf,
    pub args: Vec<&'static str>,
}

/// Known servers per language (names from `workspace::language_name`), in order of
/// preference.
pub fn candidates(lang: &str) -> &'static [(&'static str, &'static [&'static str])] {
    match lang {
        "rust" => &[("rust-analyzer", &[])],
        "python" => &[
            ("basedpyright-langserver", &["--stdio"]),
            ("pyright-langserver", &["--stdio"]),
            ("pylsp", &[]),
            ("jedi-language-server", &[]),
        ],
        "javascript" | "typescript" | "tsx" => &[("typescript-language-server", &["--stdio"])],
        "go" => &[("gopls", &[])],
        "c" | "cpp" => &[("clangd", &[])],
        "bash" => &[("bash-language-server", &["start"])],
        "html" => &[("vscode-html-language-server", &["--stdio"])],
        "css" => &[("vscode-css-language-server", &["--stdio"])],
        "json" => &[("vscode-json-language-server", &["--stdio"])],
        "yaml" => &[("yaml-language-server", &["--stdio"])],
        "toml" => &[("taplo", &["lsp", "stdio"])],
        "markdown" => &[("marksman", &["server"])],
        "java" => &[("jdtls", &[])],
        "csharp" => &[("csharp-ls", &[])],
        _ => &[],
    }
}

/// The first installed server for a language.
pub fn find(lang: &str) -> Option<ServerSpec> {
    candidates(lang).iter().find_map(|(name, args)| {
        Some(ServerSpec {
            name,
            program: agents::find_program(name)?,
            args: args.to_vec(),
        })
    })
}

/// The LSP `languageId` for a language name.
pub fn language_id(lang: &str) -> &str {
    match lang {
        "tsx" => "typescriptreact",
        "bash" => "shellscript",
        other => other,
    }
}

/// Languages that one server handles together (one process for all of them).
pub fn server_key(lang: &str) -> &str {
    match lang {
        "javascript" | "typescript" | "tsx" => "typescript",
        "c" | "cpp" => "c",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_languages() {
        assert_eq!(language_id("tsx"), "typescriptreact");
        assert_eq!(server_key("cpp"), server_key("c"));
        assert_eq!(server_key("javascript"), server_key("tsx"));
        assert!(candidates("text").is_empty());
        assert_eq!(candidates("rust")[0].0, "rust-analyzer");
    }
}
