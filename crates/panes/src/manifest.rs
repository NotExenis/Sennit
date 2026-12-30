//! `pane.toml`: the name of a pane program and how to start it on each system.
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};

/// The file in the program's folder.
pub const FILE: &str = "pane.toml";
/// The most bytes the file may have.
pub const MAX_FILE: usize = 64 * 1024;
const MAX_TITLE: usize = 80;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ManifestError {
    #[error("pane.toml is larger than 64 KB.")]
    TooLarge,
    #[error("pane.toml cannot be read: {0}")]
    Toml(String),
    #[error("The name '{0}' has to start with a letter or digit, with only letters, digits and - after it.")]
    Name(String),
    #[error("The name is longer than {0} characters.")]
    LongName(usize),
    #[error("There is already a pane named '{0}'.")]
    NameTaken(String),
    #[error(
        "The title has to be one line of at most {MAX_TITLE} characters, without hidden ones."
    )]
    Title,
    #[error("The command for {0} is empty.")]
    EmptyCommand(&'static str),
    /// They could make the command look like another one when it is shown.
    #[error("The command for {0} has characters that cannot be seen.")]
    HiddenCharacters(&'static str),
    #[error("This pane does not support {0}.")]
    NotSupported(&'static str),
    #[error("'{0}' has '..' in it or is outside the folder of the pane.")]
    Outside(String),
    /// The program works in the open project, so it would get the file of that name there.
    #[error("Write './{0}' instead of '{0}'. Without './' it is looked up in the open project, which could have its own.")]
    InProject(String),
    #[error("The path of the folder has characters that cannot be used.")]
    Folder,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub name: String,
    /// The name if the file has none.
    pub title: String,
    windows: Option<Vec<String>>,
    linux: Option<Vec<String>>,
    macos: Option<Vec<String>>,
}

/// The system as people call it, for a value of `std::env::consts::OS`.
fn system(os: &str) -> &'static str {
    match os {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        _ => "this system",
    }
}

/// The name of the program's server for Claude, which no other server may have.
pub fn server_name(name: &str) -> String {
    format!("pane-{name}")
}

/// Whether a program may have this name.
pub fn check_name(name: &str) -> Result<(), ManifestError> {
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(ManifestError::Name(name.chars().take(60).collect()));
    }
    // The characters are fine, so only the length is left to refuse.
    agents::mcp::validate_name(&server_name(name)).map_err(|_| ManifestError::LongName(43))
}

/// Characters that nobody sees, or that turn the direction of text: control characters, also line
/// ends, those that take no space, and marks behind another character.
pub fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// The title a program gives itself while it runs, fit for one line. Empty if nothing is left.
pub fn clean_title(title: &str) -> String {
    let seen = title.chars().filter(|c| !hidden(*c)).take(MAX_TITLE);
    seen.collect::<String>().trim().into()
}

/// The name after `-m`, as in `python -m name`, and its place in the command. Python looks for it
/// in the folder it works in first.
pub fn module(command: &[String]) -> Option<(usize, &str)> {
    for (i, arg) in command.iter().enumerate().skip(1) {
        let Some(flags) = arg.strip_prefix('-').filter(|f| !f.starts_with('-')) else {
            continue;
        };
        if let Some(name) = flags.strip_prefix('m').filter(|n| !n.is_empty()) {
            return Some((i, name));
        }
        // Also at the end of several, as in `-um`.
        if flags.ends_with('m') && flags.chars().all(|c| c.is_ascii_alphabetic()) {
            return command.get(i + 1).map(|name| (i + 1, name.as_str()));
        }
    }
    None
}

impl Manifest {
    /// Reads the text of a `pane.toml`. What it does not know is ignored.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        #[derive(Deserialize)]
        struct File {
            name: String,
            title: Option<String>,
            command: Commands,
        }
        #[derive(Deserialize)]
        struct Commands {
            windows: Option<Vec<String>>,
            linux: Option<Vec<String>>,
            macos: Option<Vec<String>>,
        }
        if text.len() > MAX_FILE {
            return Err(ManifestError::TooLarge);
        }
        let file: File =
            toml::from_str(text).map_err(|e| ManifestError::Toml(e.message().to_string()))?;
        check_name(&file.name)?;
        let title = file.title.as_deref().map(str::trim).unwrap_or_default();
        if title.chars().count() > MAX_TITLE || title.chars().any(hidden) {
            return Err(ManifestError::Title);
        }
        let manifest = Self {
            title: if title.is_empty() { &file.name } else { title }.to_string(),
            name: file.name,
            windows: file.command.windows,
            linux: file.command.linux,
            macos: file.command.macos,
        };
        for os in ["windows", "linux", "macos"] {
            let Some(command) = manifest.written(os) else {
                continue;
            };
            if command.first().is_none_or(|c| c.trim().is_empty()) {
                return Err(ManifestError::EmptyCommand(system(os)));
            }
            if command.iter().any(|c| c.chars().any(hidden)) {
                return Err(ManifestError::HiddenCharacters(system(os)));
            }
        }
        Ok(manifest)
    }

    /// The command for a system as it is in the file.
    fn written(&self, os: &str) -> Option<&[String]> {
        match os {
            "windows" => self.windows.as_deref(),
            "linux" => self.linux.as_deref(),
            "macos" => self.macos.as_deref(),
            _ => None,
        }
    }

    /// The command to show, approve and start on this system. `folder` is where the `pane.toml`
    /// is, as a full path. Looks at files, so not for the UI thread.
    ///
    /// The program works in the open project, so what belongs to the pane gets its full path
    /// here: a relative program, a program with a plain name that is in the folder (any other is
    /// looked up on `PATH` when it starts), and arguments that start with `./`. Another argument that
    /// names something in the folder is refused: it would be a file of the project.
    pub fn command(&self, folder: &Path) -> Result<Vec<String>, ManifestError> {
        let os = std::env::consts::OS;
        let not_supported = ManifestError::NotSupported(system(os));
        let Some((program, args)) = self.written(os).and_then(<[_]>::split_first) else {
            return Err(not_supported);
        };
        let path = Path::new(program);
        let plain = path.components().count() == 1
            && matches!(path.components().next(), Some(Component::Normal(_)))
            && !program.ends_with(std::path::is_separator);
        let program = if path.is_absolute() || (plain && !folder.join(path).is_file()) {
            program.clone()
        } else {
            inside(folder, program)?
        };
        let mut command = vec![program];
        let module = module(self.written(os).unwrap_or_default()).map(|(at, _)| at);
        for (i, arg) in args.iter().enumerate() {
            let own = arg
                .strip_prefix('.')
                .is_some_and(|rest| rest.starts_with(std::path::is_separator));
            // Not `.`, and not what starts with `..`: that is outside the folder.
            let named = Path::new(arg)
                .components()
                .find(|c| *c != Component::CurDir)
                .is_some_and(|c| matches!(c, Component::Normal(_)));
            if !own
                && named
                && module != Some(i + 1)
                && !Path::new(arg).is_absolute()
                && folder.join(arg).exists()
            {
                // With a `..` in it, `./` would not help.
                inside(folder, arg)?;
                return Err(ManifestError::InProject(arg.clone()));
            }
            command.push(if own {
                inside(folder, arg)?
            } else {
                arg.clone()
            });
        }
        Ok(command)
    }
}

/// The full path of something in the folder. Links may lead out of it: the `python` of a virtual
/// environment is one, and who made the folder decides what runs anyway.
fn inside(folder: &Path, relative: &str) -> Result<String, ManifestError> {
    let outside = || ManifestError::Outside(relative.to_string());
    let mut path = PathBuf::from(folder);
    for part in Path::new(relative).components() {
        match part {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            _ => return Err(outside()),
        }
    }
    // A part such as `C:x` replaces the whole path on Windows.
    if !path.starts_with(folder) {
        return Err(outside());
    }
    path.into_os_string()
        .into_string()
        .map_err(|_| ManifestError::Folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TUTOR: &str = r#"
        name = "tutor"
        title = "ML tutor"
        [command]
        windows = ["tutor.exe"]
        linux = ["./tutor"]
        macos = ["./tutor", "--mac"]
    "#;

    fn here(command: &[&str]) -> Manifest {
        let command = Some(command.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        Manifest {
            name: "a".into(),
            title: "a".into(),
            windows: command.clone(),
            linux: command.clone(),
            macos: command,
        }
    }

    fn with(name: &str, command: &str) -> Result<Manifest, ManifestError> {
        Manifest::parse(&format!("name = {name}\n[command]\nlinux = {command}"))
    }

    #[test]
    fn has_a_command_per_system() {
        let m = Manifest::parse(TUTOR).unwrap();
        assert_eq!((m.name.as_str(), m.title.as_str()), ("tutor", "ML tutor"));
        assert_eq!(m.written("windows").unwrap(), ["tutor.exe"]);
        assert_eq!(m.written("linux").unwrap(), ["./tutor"]);
        assert_eq!(m.written("macos").unwrap(), ["./tutor", "--mac"]);
        assert_eq!(m.written("freebsd"), None);
    }

    #[test]
    fn what_is_missing_has_a_clear_text() {
        let none = Manifest::parse("name = \"a\"\nicon = 3\n[command]\namiga = [\"a\"]").unwrap();
        assert_eq!(none.title, "a");
        let text = none.command(Path::new("x")).unwrap_err().to_string();
        assert!(text.starts_with("This pane does not support "), "{text}");
        for (bad, why) in [
            ("", "name"),
            ("name = \"a\"", "command"),
            ("name = 3\n[command]", "string"),
        ] {
            let text = Manifest::parse(bad).unwrap_err().to_string();
            assert!(text.contains(why), "{text}");
        }
        assert_eq!(
            Manifest::parse(&" ".repeat(MAX_FILE + 1)),
            Err(ManifestError::TooLarge)
        );
    }

    #[test]
    fn names_fit_a_server_for_claude() {
        for good in ["a", "Tutor-2", "3d", &"a".repeat(43)] {
            assert_eq!(check_name(good), Ok(()), "{good}");
        }
        for bad in ["", "-a", "a_b", "a__b", "a b", "é", "../a", "a.b"] {
            assert!(
                matches!(check_name(bad), Err(ManifestError::Name(_))),
                "{bad}"
            );
        }
        assert_eq!(
            check_name(&"a".repeat(44)),
            Err(ManifestError::LongName(43))
        );
    }

    #[test]
    fn a_command_can_be_read_by_people() {
        assert_eq!(with("'a'", "[]"), Err(ManifestError::EmptyCommand("Linux")));
        assert_eq!(
            with("'a'", "[' ']"),
            Err(ManifestError::EmptyCommand("Linux"))
        );
        for bad in [
            "a\\nb",
            "a\\u202Eb",
            "a\\u200Bb",
            "a\\u180Eb",
            "a\\U000E0041",
            "\\u001B[1A",
        ] {
            assert_eq!(
                with("'a'", &format!("['a', \"{bad}\"]")),
                Err(ManifestError::HiddenCharacters("Linux")),
                "{bad}"
            );
        }
        assert!(with("'a'", "['./größe', '']").is_ok());
    }

    #[test]
    fn a_title_fits_on_one_line() {
        assert_eq!(clean_title(" a\u{202e}b\nc "), "abc");
        assert_eq!(clean_title(&"ü".repeat(500)).chars().count(), MAX_TITLE);
        assert_eq!(clean_title("\n"), "");
    }

    #[test]
    fn the_module_of_a_command_is_found() {
        let found = |line: &str| {
            let command: Vec<String> = line.split(' ').map(String::from).collect();
            module(&command).map(|(i, name)| (i, name.to_string()))
        };
        assert_eq!(
            found("python -m http.server"),
            Some((2, "http.server".into()))
        );
        assert_eq!(found("python -u -um tutor x"), Some((3, "tutor".into())));
        assert_eq!(found("python -mtutor"), Some((1, "tutor".into())));
        for none in ["python x.py", "python -m", "x --m a", "-m a", "x --from y"] {
            assert_eq!(found(none), None, "{none}");
        }
    }

    #[test]
    fn what_belongs_to_the_pane_gets_its_full_path() {
        let folder = std::env::temp_dir().join(format!("pane-manifest-{}", std::process::id()));
        // Beside the folder, so outside it.
        std::fs::create_dir_all(folder.join("bin")).unwrap();
        let folder = folder.join("pane");
        std::fs::create_dir_all(folder.join("bin")).unwrap();
        std::fs::write(folder.join("own-tool"), "").unwrap();
        let full = |parts: &[&str]| {
            let mut path = folder.clone();
            path.extend(parts);
            path.to_str().unwrap().to_string()
        };
        let command = |c: &[&str]| here(c).command(&folder);

        assert_eq!(command(&["own-tool"]).unwrap(), [full(&["own-tool"])]);
        assert_eq!(command(&["./own-tool"]).unwrap(), [full(&["own-tool"])]);
        assert_eq!(command(&["bin/x"]).unwrap(), [full(&["bin", "x"])]);
        assert_eq!(
            command(&["python", "-u", "./tutor.py", "data.csv", "../x"]).unwrap(),
            ["python", "-u", &full(&["tutor.py"]), "data.csv", "../x"]
        );
        std::fs::write(folder.join("tutor.py"), "").unwrap();
        for bad in ["tutor.py", "bin"] {
            assert_eq!(
                command(&["python", bad]),
                Err(ManifestError::InProject(bad.into())),
                "{bad}"
            );
            // What the refusal says to write is accepted.
            assert!(command(&["python", &format!("./{bad}")]).is_ok(), "{bad}");
        }
        assert_eq!(
            command(&["python", "bin/../tutor.py"]),
            Err(ManifestError::Outside("bin/../tutor.py".into()))
        );
        for good in ["-u", ".", "..", "../bin", "", "other.py"] {
            assert!(command(&["python", "./tutor.py", good]).is_ok(), "{good}");
        }
        // A module, not a file. The user is told about it instead.
        assert!(command(&["python", "-m", "bin"]).is_ok());
        let elsewhere = std::env::current_exe().unwrap();
        let elsewhere = elsewhere.to_str().unwrap();
        assert_eq!(command(&[elsewhere]).unwrap(), [elsewhere]);

        for bad in ["../x", "./../x", "bin/../../x", ".."] {
            assert_eq!(
                command(&[bad]),
                Err(ManifestError::Outside(bad.into())),
                "{bad}"
            );
        }
        assert!(command(&["python", "./../x.py"]).is_err());
        if cfg!(windows) {
            for bad in ["\\x", "C:x", "./C:x", "..\\x", "bin\\..\\..\\x"] {
                assert!(command(&[bad]).is_err(), "{bad}");
            }
        }
        std::fs::remove_dir_all(folder.parent().unwrap()).unwrap();
    }
}
