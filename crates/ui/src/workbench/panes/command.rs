//! Commands of pane programs: reading, checking and showing them. A program works in the open
//! project, so a command must not mean a file of that project by accident.
use super::from_ext::folder_now;
use ::panes::{manifest, Manifest, Source};
use std::path::Path;

const MAX_TITLE: usize = 80;

/// Splits a typed command into words. On Windows a backslash is part of a path.
fn split_command(line: &str) -> Result<Vec<String>, String> {
    if !cfg!(windows) {
        return agents::mcp::split_command(line).map_err(str::to_owned);
    }
    let (mut words, mut word, mut quote) = (vec![], None::<String>, None);
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err("A quote is not closed.".into());
    }
    words.extend(word);
    Ok(words)
}

/// A command as one line that `split_command` reads back.
pub(super) fn join_command(command: &[String]) -> String {
    let quote = |w: &String| {
        let special =
            |c: char| c.is_whitespace() || "'\"".contains(c) || (c == '\\' && !cfg!(windows));
        if w.is_empty() || w.contains(special) {
            format!("'{}'", w.replace('\'', "'\"'\"'"))
        } else {
            w.clone()
        }
    };
    command.iter().map(quote).collect::<Vec<_>>().join(" ")
}

/// A command for the user to check: characters that cannot be seen are written out.
pub(super) fn shown_command(command: &[String]) -> String {
    let mut shown = String::new();
    for c in join_command(command).chars() {
        // The second also knows characters that have no meaning yet.
        if manifest::hidden(c) || (c != '{' && c.escape_debug().any(|c| c == '{')) {
            shown.extend(c.escape_unicode());
        } else {
            shown.push(c);
        }
    }
    shown
}

/// The command a program has now. Reads files: for worker threads.
pub(super) fn command_now(source: &Source) -> Result<Vec<String>, String> {
    match source {
        Source::Command(command) => check_typed(command).map(|()| command.clone()),
        Source::Folder(folder) => read_manifest(folder).map(|(_, command)| command),
        Source::Extension { id, folder } => {
            read_manifest(&folder_now(id, folder)?).map(|(_, command)| command)
        }
    }
}

pub(super) fn read_manifest(folder: &Path) -> Result<(Manifest, Vec<String>), String> {
    use std::io::Read;
    let path = folder.join(manifest::FILE);
    let file = std::fs::File::open(&path)
        .map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let mut text = String::new();
    file.take(manifest::MAX_FILE as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let manifest = Manifest::parse(&text).map_err(|e| e.to_string())?;
    let command = manifest.command(folder).map_err(|e| e.to_string())?;
    Ok((manifest, command))
}

/// The part of an argument that looks like a script and would be looked up in the open project.
fn script_of_project(arg: &str) -> Option<&str> {
    const SCRIPTS: [&str; 20] = [
        "py", "pyw", "js", "mjs", "cjs", "ts", "mts", "tsx", "rb", "ps1", "sh", "bash", "bat",
        "cmd", "lua", "pl", "php", "vbs", "jar", "exe",
    ];
    // Of `--script=x.py`, the part after the sign.
    let value = match arg.split_once('=') {
        Some((_, value)) if arg.starts_with('-') => value,
        _ => arg,
    };
    // Options, addresses and packages such as `@scope/server`.
    if value.starts_with(['-', '@']) || value.contains("://") {
        return None;
    }
    let path = Path::new(value);
    let script = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SCRIPTS.iter().any(|s| e.eq_ignore_ascii_case(s)));
    let looked_up = !path.is_absolute() && !path.has_root();
    (looked_up && (script || path.components().count() > 1)).then_some(value)
}

/// What the open project could put in the place of a part of this command, for the question.
pub(super) fn from_project(command: &[String]) -> Option<String> {
    let module = manifest::module(command);
    if let Some((_, name)) = module {
        return Some(format!(
            "The name after -m is looked up in the open project first. A project could bring its \
             own “{}”, which would run instead.",
            shown_command(&[name.to_string()])
        ));
    }
    let of_project = |a: &String| {
        let own = script_of_project(a).or((a == ".").then_some("."));
        own.map(String::from)
    };
    let arg = command.iter().skip(1).find_map(of_project)?;
    Some(format!(
        "“{}” is looked up in the open project, so every project can bring its own.",
        shown_command(&[arg])
    ))
}

pub(super) fn check_title(title: &str) -> Result<String, String> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE {
        return Err(format!("Enter a title of at most {MAX_TITLE} characters."));
    }
    Ok(title.into())
}

/// Whether the user may start this by hand. It works in the open project, so nothing in it may be
/// a file that is looked up there.
fn check_typed(command: &[String]) -> Result<(), String> {
    let program = command.first().map(String::as_str).unwrap_or_default();
    if program.trim().is_empty() {
        return Err("Enter the command that starts the program.".into());
    }
    let path = Path::new(program);
    if !path.is_absolute() && path.components().count() > 1 {
        return Err("Enter the full path of the program, or only its name.".into());
    }
    let module = manifest::module(command).map(|(at, _)| at);
    let mut args = command.iter().enumerate().skip(1);
    let script = args.find_map(|(i, a)| script_of_project(a).filter(|_| Some(i) != module));
    match script {
        Some(arg) => Err(format!(
            "Enter the full path of “{arg}”. Otherwise it is looked up in the open project."
        )),
        None => Ok(()),
    }
}

/// Reads and checks a command the user typed.
pub(super) fn typed_command(line: &str) -> Result<Vec<String>, String> {
    let command = split_command(line)?;
    check_typed(&command)?;
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::panes::Saved;

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(String::from).collect()
    }

    #[core::prelude::v1::test]
    fn a_changed_command_asks_again() {
        let folder = std::env::temp_dir().join(format!("sennit-test-card-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let write = |args: &str| {
            let command = format!("['python', '-u'{args}]");
            let text = format!(
                "name = 'tutor'\n[command]\nwindows = {command}\nlinux = {command}\nmacos = {command}"
            );
            std::fs::write(folder.join(manifest::FILE), text).unwrap();
        };
        write("");
        let (manifest, command) = read_manifest(&folder).unwrap();
        assert_eq!((manifest.name.as_str(), command.len()), ("tutor", 2));
        let mut program = Saved {
            name: "tutor".into(),
            title: "Tutor".into(),
            source: Source::Folder(folder.clone()),
            on: false,
            approved: None,
            project: None,
            folders: Default::default(),
        };
        assert!(!program.is_approved(&command));
        program.approved = Some(command);
        assert!(program.is_approved(&command_now(&program.source).unwrap()));
        write(", '--all'");
        assert!(!program.is_approved(&command_now(&program.source).unwrap()));
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(command_now(&program.source).is_err());
    }

    #[core::prelude::v1::test]
    fn a_command_survives_being_shown_and_typed() {
        for command in [
            vec!["python", "C:\\my panes\\a.py", "--name=it's"],
            vec!["a", "", "b\"c", "'"],
            vec!["C:\\x\\y.exe", "\\"],
        ] {
            let command: Vec<String> = command.into_iter().map(String::from).collect();
            assert_eq!(split_command(&join_command(&command)).unwrap(), command);
        }
        assert!(split_command("python 'a").is_err());
        if cfg!(windows) {
            assert_eq!(
                split_command(r#"python "C:\a b\c.py"  D:\x.py"#).unwrap(),
                ["python", r"C:\a b\c.py", r"D:\x.py"]
            );
        }
    }

    #[core::prelude::v1::test]
    fn nothing_in_a_shown_command_is_invisible() {
        let shown = |w: &str| shown_command(&[w.to_string()]);
        assert_eq!(shown("größe{1}\\x").replace('\'', ""), "größe{1}\\x");
        assert_eq!(shown("a\u{202e}b"), "a\\u{202e}b");
        assert_eq!(shown("a\u{200b}"), "a\\u{200b}");
        assert_eq!(shown("a\nb"), "'a\\u{a}b'");
        assert_eq!(shown("a\u{e0041}\u{180e}"), "a\\u{e0041}\\u{180e}");
    }

    #[core::prelude::v1::test]
    fn a_typed_command_names_no_file_of_the_project() {
        for good in [
            "python",
            "npx -y @scope/server --port=80",
            "uvx tutor http://127.0.0.1/a",
            "python -m http.server",
            "python -m tools.py",
        ] {
            assert!(typed_command(good).is_ok(), "{good}");
        }
        let full = std::env::temp_dir().join("tutor.py");
        assert!(typed_command(&format!("python '{}'", full.display())).is_ok());
        for bad in [
            "",
            "''",
            "./tutor",
            "bin/tutor",
            "python tutor.py",
            "python -u TUTOR.PY",
            "python ./tutor",
            "python tools/tutor",
            "node index.js",
            "x --script=run.sh",
            "python -m a b.py",
        ] {
            assert!(typed_command(bad).is_err(), "{bad}");
        }
        let said = typed_command("x --script=run.sh").unwrap_err();
        assert!(said.contains("“run.sh”"), "{said}");
        // One that was saved before this was checked does not start either.
        assert!(command_now(&Source::Command(words("python tutor.py"))).is_err());
        assert!(check_title(" ").is_err() && check_title(&"a".repeat(81)).is_err());
        assert_eq!(check_title(" Tutor ").unwrap(), "Tutor");
    }

    #[core::prelude::v1::test]
    fn the_question_says_what_a_project_can_replace() {
        let said = |line: &str| from_project(&words(line)).unwrap_or_default();
        assert!(said("python -m tutor").contains("own “tutor”"));
        assert!(said("python -um tutor").contains("own “tutor”"));
        assert!(said("python run.py").contains("“run.py”"));
        assert!(said("node .").contains("“.”"));
        assert_eq!(said("npx -y tutor"), "");
    }
}
