//! Format document: runs the usual command-line formatter for the file's language, if it is
//! installed. Nothing is downloaded or installed; the text goes in on stdin and the
//! formatted text comes back on stdout.
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A formatter invocation: program, arguments, and its name for messages.
#[derive(Debug, Clone, PartialEq)]
pub struct Formatter {
    pub name: &'static str,
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// How long a formatter may run.
const TIMEOUT: Duration = Duration::from_secs(20);

/// The candidates for a language, in order of preference: (program, args). `{path}` in an
/// argument is replaced by the file's path (formatters use it to pick rules and parsers).
fn candidates(lang: &str, path: &Path) -> Vec<(&'static str, Vec<String>)> {
    let p = path.to_string_lossy().into_owned();
    let v = |a: &[&str]| -> Vec<String> { a.iter().map(|s| s.replace("{path}", &p)).collect() };
    match lang {
        "rust" => vec![("rustfmt", v(&["--edition", &rust_edition(path)]))],
        "python" => vec![
            ("ruff", v(&["format", "--stdin-filename", "{path}", "-"])),
            ("black", v(&["-q", "--stdin-filename", "{path}", "-"])),
        ],
        "javascript" | "typescript" | "tsx" | "css" | "html" | "json" | "yaml" | "markdown" => {
            vec![("prettier", v(&["--stdin-filepath", "{path}"]))]
        }
        "go" => vec![("gofmt", vec![])],
        "c" | "cpp" | "java" | "csharp" => {
            vec![("clang-format", v(&["--assume-filename={path}"]))]
        }
        "bash" => vec![("shfmt", v(&["-filename", "{path}"]))],
        "toml" => vec![("taplo", v(&["format", "-"]))],
        _ => vec![],
    }
}

/// Every formatter this language could use, for the "not installed" message.
pub fn known_names(lang: &str) -> Vec<&'static str> {
    candidates(lang, Path::new("x"))
        .into_iter()
        .map(|(n, _)| n)
        .collect()
}

/// The first installed formatter for `path`. A project's own `node_modules/.bin/prettier`
/// is preferred over a global one (it has the project's version and plugins).
pub fn find(path: &Path, project: Option<&Path>) -> Option<Formatter> {
    let lang = crate::workspace::language_name(path);
    candidates(lang, path).into_iter().find_map(|(name, args)| {
        let local = (name == "prettier")
            .then(|| project.map(|p| p.join("node_modules").join(".bin").join(name)))
            .flatten()
            .filter(|p| p.is_file());
        let program = local.or_else(|| agents::find_program(name))?;
        Some(Formatter {
            name,
            program,
            args,
        })
    })
}

/// The `edition` from the nearest `Cargo.toml` above `path` (rustfmt reading stdin does not
/// look for it), else 2021. A workspace-inherited edition also falls back to 2021.
fn rust_edition(path: &Path) -> String {
    let found = path.ancestors().skip(1).find_map(|dir| {
        let text = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
        Some(edition_in(&text))
    });
    found.flatten().unwrap_or_else(|| "2021".into())
}

fn edition_in(cargo_toml: &str) -> Option<String> {
    cargo_toml.lines().find_map(|l| {
        let l = l.trim();
        let rest = l.strip_prefix("edition")?.trim_start().strip_prefix('=')?;
        let v = rest.trim().trim_matches('"');
        (v.len() == 4 && v.bytes().all(|b| b.is_ascii_digit())).then(|| v.to_string())
    })
}

/// Runs `f` on `text` with `cwd` as working directory (so it finds the project's config).
/// Returns the formatted text, or the formatter's error output. Must run inside tokio.
pub async fn run(f: Formatter, text: String, cwd: Option<PathBuf>) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    let mut cmd = tokio::process::Command::new(&f.program);
    cmd.args(&f.args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = cwd.filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    agents::quiet(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {}: {e}", f.name))?;
    let mut stdin = child.stdin.take();
    let write = async move {
        if let Some(s) = stdin.as_mut() {
            let _ = s.write_all(text.as_bytes()).await;
        }
        drop(stdin);
    };
    let out = async {
        let (_, out) = tokio::join!(write, child.wait_with_output());
        out
    };
    let out = tokio::time::timeout(TIMEOUT, out)
        .await
        .map_err(|_| format!("{} took too long and was stopped.", f.name))?
        .map_err(|e| format!("{} failed: {e}", f.name))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        return Err(format!("{} could not format the file. {first}", f.name)
            .trim()
            .to_string());
    }
    String::from_utf8(out.stdout)
        .map_err(|_| format!("{} returned text that is not UTF-8.", f.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn reads_the_crate_edition() {
        assert_eq!(
            edition_in("[package]\nedition = \"2018\"\n"),
            Some("2018".into())
        );
        assert_eq!(edition_in("edition.workspace = true"), None);
        assert_eq!(edition_in("name = \"x\""), None);
    }

    #[core::prelude::v1::test]
    fn knows_formatters_by_language() {
        assert_eq!(known_names("python"), ["ruff", "black"]);
        assert!(known_names("text").is_empty());
        let c = candidates("cpp", Path::new("/a/b.cc"));
        assert_eq!(c[0].1, ["--assume-filename=/a/b.cc"]);
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn runs_a_formatter_over_stdin() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let tr = |args: &[&str]| Formatter {
            name: "tr",
            program: "tr".into(),
            args: args.iter().map(|s| s.to_string()).collect(),
        };
        let out = rt.block_on(run(tr(&["a-z", "A-Z"]), "hi\n".into(), None));
        assert_eq!(out.unwrap(), "HI\n");
        let bad = rt.block_on(run(tr(&["--no-such-flag"]), "x".into(), None));
        assert!(bad
            .unwrap_err()
            .starts_with("tr could not format the file."));
    }
}
