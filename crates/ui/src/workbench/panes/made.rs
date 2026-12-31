//! Programs Claude writes for the pane. Each gets a folder of the app: nothing of the open project
//! decides what runs, and the project's git does not see it. Written only after the user's yes.
use ::panes::manifest::{self, clean_title, hidden};
use ::panes::{Manifest, Saved, Source};
use std::path::{Path, PathBuf};

/// The file with Claude's code.
pub(super) const MAIN: &str = "main.py";
const MAX_CODE: usize = 200_000;

fn root() -> PathBuf {
    super::super::data_root().join("pane-programs")
}

/// Whether a program with this name would find files of an earlier one.
pub(super) fn left_behind(name: &str) -> bool {
    root().join(name).exists() || super::super::data_root().join("panes").join(name).exists()
}

/// The folder of a program Claude wrote.
pub(super) fn folder(program: &Saved) -> Option<&Path> {
    match &program.source {
        Source::Folder(folder) if folder.starts_with(root()) => Some(folder),
        _ => None,
    }
}

pub(super) fn main_file(folder: &Path) -> String {
    folder.join(MAIN).to_string_lossy().into_owned()
}

/// What lets Claude read and change the files in the folder without a question.
pub(super) fn file_rules(folder: &Path) -> Vec<String> {
    let path = folder.to_string_lossy().replace('\\', "/");
    // The CLI wants `//c/folder` for `C:\folder`.
    let path = match path.split_once(':') {
        Some((drive, rest)) if drive.len() == 1 => format!("/{}{rest}", drive.to_lowercase()),
        _ => path,
    };
    // Brackets and stars would make it another rule.
    if path.contains(['(', ')', '*', '?', '[', ']', '{', '}']) {
        return Vec::new();
    }
    ["Read", "Edit"]
        .map(|tool| format!("{tool}(/{path}/**)"))
        .to_vec()
}

fn manifest_text(name: &str, title: &str) -> String {
    let quoted = |s: &str| serde_json::Value::from(s).to_string();
    let command = |python: &str| format!("[{}, {}]", quoted(python), quoted(&format!("./{MAIN}")));
    format!(
        "name = {}\ntitle = {}\n\n[command]\nwindows = {}\nlinux = {}\nmacos = {}\n",
        quoted(name),
        quoted(title),
        command("python"),
        command("python3"),
        command("python3"),
    )
}

/// The program as it will be saved, and what it will run. Nothing is written yet.
pub(super) fn plan(
    name: &str,
    title: &str,
    code: &str,
    project: Option<String>,
) -> Result<(Saved, Vec<String>), String> {
    let title = clean_title(title);
    if title.is_empty() {
        return Err("It needs a title.".into());
    }
    if code.trim().is_empty() || code.len() > MAX_CODE {
        return Err(format!("The code has to have 1 to {MAX_CODE} bytes."));
    }
    // The user is shown the code, so everything in it has to be there to see.
    if let Some(c) = code
        .chars()
        .find(|c| hidden(*c) && !matches!(c, '\n' | '\t' | '\r'))
    {
        return Err(format!(
            "The code contains the invisible character {}. Write it as an escape.",
            c.escape_unicode()
        ));
    }
    let folder = root().join(name);
    let manifest = Manifest::parse(&manifest_text(name, &title)).map_err(|e| e.to_string())?;
    let command = manifest.command(&folder).map_err(|e| e.to_string())?;
    let program = Saved {
        name: name.into(),
        title,
        source: Source::Folder(folder),
        on: false,
        approved: None,
        project,
        folders: Default::default(),
    };
    Ok((program, command))
}

/// Writes the files of a program that was planned. Never into a folder that is there. `helper`: the
/// Python package, of which every program gets a copy, so that it stays as it is.
pub(super) fn write(program: &Saved, code: &str, helper: &Path) -> Result<(), String> {
    let folder = folder(program).ok_or("It has no folder.")?;
    let all = || -> std::io::Result<()> {
        std::fs::create_dir_all(root())?;
        std::fs::create_dir(folder)?;
        let copy = folder.join(helper.file_name().unwrap_or_default());
        std::fs::create_dir(&copy)?;
        for file in std::fs::read_dir(helper)? {
            let file = file?;
            if file.file_type()?.is_file() {
                std::fs::copy(file.path(), copy.join(file.file_name()))?;
            }
        }
        std::fs::write(
            folder.join(manifest::FILE),
            manifest_text(&program.name, &program.title),
        )?;
        std::fs::write(folder.join(MAIN), code)
    };
    all().map_err(|e| format!("Could not write {}: {e}", folder.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_planned_program_runs_its_own_file() {
        let (program, command) = plan("a-1", "Say \"hi\"\\ [x]", "print(1)\n", None).unwrap();
        assert_eq!(program.title, "Say \"hi\"\\ [x]");
        let folder = folder(&program).unwrap();
        assert_eq!(command.len(), 2);
        assert_eq!(command[1], main_file(folder));
        assert!(!folder.exists(), "nothing is written before the yes");
    }

    #[core::prelude::v1::test]
    fn code_that_cannot_be_shown_is_refused() {
        assert!(plan("a", "A", "x = 'é ✓'\r\n\ty = 2", None).is_ok());
        for bad in ["", " \n", "a = 1 # \u{202e}", "a\u{200b} = 1"] {
            assert!(plan("a", "A", bad, None).is_err(), "{bad:?}");
        }
        assert!(plan("a", "\u{200b}", "x", None).is_err());
        assert!(plan("a", "A", &"x".repeat(MAX_CODE + 1), None).is_err());
    }

    #[core::prelude::v1::test]
    fn file_rules_are_for_the_folder_alone() {
        let rules = |p: &str| file_rules(Path::new(p));
        assert_eq!(
            rules("/home/a/x"),
            ["Read(//home/a/x/**)", "Edit(//home/a/x/**)"]
        );
        assert_eq!(rules("C:\\Data\\x")[1], "Edit(//c/Data/x/**)");
        assert!(rules("/home/a*/x").is_empty());
    }
}
