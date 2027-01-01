//! Which language server to run for a language: one the user installed through the app, or else
//! one that is on `PATH`.
use crate::{catalog, install};
use std::path::{Path, PathBuf};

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
        "php" => &[
            ("intelephense", &["--stdio"]),
            ("phpactor", &["language-server"]),
        ],
        // The proofs of a Rattle program; Rattle itself has no server yet.
        "antt" => &[("antt", &["lsp"])],
        // Part of the compiler; it switches to the version the project pins by itself.
        "blood" => &[("blood", &["lsp"])],
        _ => &[],
    }
}

/// The server to run for a language in the folder `root`: from `servers`, the app's own folder, or
/// else from `PATH`. May run a program for a moment.
pub fn find_for(lang: &str, servers: &Path, root: &Path) -> Option<ServerSpec> {
    let own = candidates(lang).iter().find_map(|(name, args)| {
        let entry = catalog::CATALOG
            .iter()
            .find(|e| e.programs.contains(name))?;
        Some(ServerSpec {
            name,
            program: install::program(entry, servers, name)?,
            args: args.to_vec(),
        })
    });
    own.or_else(|| find(lang).filter(|s| !is_placeholder(&s.program, root)))
}

/// rustup puts a `rust-analyzer` next to itself that only says that the real one is missing,
/// unless that was added to the toolchain used in this folder.
pub fn is_placeholder(program: &Path, root: &Path) -> bool {
    let from_rustup = program.file_stem().is_some_and(|n| n == "rust-analyzer")
        && program
            .parent()
            .is_some_and(|d| agents::find_in(d, "rustup").is_some());
    if !from_rustup {
        return false;
    }
    let mut cmd = std::process::Command::new(program);
    cmd.arg("--version")
        .current_dir(root)
        .stdin(std::process::Stdio::null());
    agents::quiet_std(&mut cmd)
        .output()
        .is_ok_and(|o| !o.status.success())
}

/// The first server for a language that is on `PATH`.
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

    #[cfg(unix)]
    #[test]
    fn knows_the_placeholder_of_rustup() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("sennit-shim-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let script = |name: &str, code: i32| {
            let p = d.join(name);
            std::fs::write(&p, format!("#!/bin/sh\nexit {code}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let ra = script("rust-analyzer", 1);
        assert!(!is_placeholder(&ra, &d), "not from rustup");
        script("rustup", 0);
        assert!(is_placeholder(&ra, &d));
        assert!(!is_placeholder(&script("rust-analyzer", 0), &d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn maps_languages() {
        assert_eq!(language_id("tsx"), "typescriptreact");
        assert_eq!(server_key("cpp"), server_key("c"));
        assert_eq!(server_key("javascript"), server_key("tsx"));
        assert_eq!(candidates("php")[0].0, "intelephense");
        assert_eq!(language_id("php"), "php");
        assert!(candidates("text").is_empty());
        assert_eq!(candidates("rust")[0].0, "rust-analyzer");
    }
}
