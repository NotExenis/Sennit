//! The folders a program in the pane can use: its own, the open project, and those the user picked for
//! it. Where the system does not limit files, picking one only tells the program where it is.
use super::super::Workbench;
use super::{from_ext, Spec};
use ::panes::{lock, manifest, Saved, Source, Start, ToProgram};
use gpui_kit::*;
use std::path::{Path, PathBuf};

/// The most folders a program can ask for.
const MOST: usize = 10;
const MAX_NAME: usize = 60;
const TOO_MUCH: &str = "has too much in it, such as a whole drive. Pick one inside.";

/// Where a program itself is.
pub(super) fn own(spec: &Spec) -> Vec<PathBuf> {
    let source = match &spec.source {
        Source::Folder(folder) => Some(folder.clone()),
        // Its programs can share files.
        Source::Extension { id, .. } => Some(from_ext::place_of(id)),
        Source::Command(_) => None,
    };
    source.into_iter().chain(named(&spec.command)).collect()
}

/// The folders of the files a command names, such as a script.
fn named(command: &[String]) -> impl Iterator<Item = PathBuf> + '_ {
    let paths = command.iter().skip(1).map(Path::new);
    paths.filter(|p| p.is_absolute()).filter_map(|p| {
        let folder = if p.is_dir() { p } else { p.parent()? };
        Some(folder.to_path_buf())
    })
}

/// Opens the project to the program, which works there. If that would be too much, it works in the
/// folder for its files. Looks at folders: for worker threads.
pub(super) fn prepare(start: &mut Start, data: PathBuf) {
    let Some(lock) = start.lock.as_mut().filter(|_| lock::LIMITS_FILES) else {
        return;
    };
    if lock::can_open(&start.folder) {
        lock.read.push(start.folder.clone());
    } else {
        start.folder.clone_from(&data);
    }
    // Otherwise matplotlib looks for its fonts at every start.
    let place = data.join(".matplotlib").into_os_string();
    start.env.push(("MPLCONFIGDIR".into(), place));
}

/// Whether a program may give a folder this name, which the user reads in the settings.
fn check_name(program: &Saved, id: &str) -> Result<(), String> {
    let fits = !id.trim().is_empty() && id.chars().count() <= MAX_NAME;
    if !fits || id.chars().any(manifest::hidden) {
        return Err(format!(
            "A folder needs a name of at most {MAX_NAME} characters."
        ));
    }
    if program.folders.len() >= MOST && !program.folders.contains_key(id) {
        return Err(format!("A program can have at most {MOST} folders."));
    }
    Ok(())
}

/// The folders Claude suggests for a program, without those it has. The paths are the real ones, as the
/// user decides by them. Looks at the disk: for worker threads.
pub(super) fn suggested(
    program: &Saved,
    folders: Vec<(String, String)>,
) -> Result<Vec<(String, PathBuf)>, String> {
    let mut program = program.clone();
    let mut new = Vec::new();
    for (id, path) in folders {
        check_name(&program, &id)?;
        let folder = real_folder(&path)?;
        if program.folders.get(&id) != Some(&folder) {
            program.folders.insert(id.clone(), folder.clone());
            new.push((id, folder));
        }
    }
    Ok(new)
}

fn real_folder(path: &str) -> Result<PathBuf, String> {
    // Only looking at a folder on a server can already sign the user in there.
    let on_server = |p: &str| p.starts_with("\\\\") || p.starts_with("//");
    if path.chars().any(manifest::hidden) || on_server(path) || !Path::new(path).is_absolute() {
        return Err(format!(
            "“{}” is not the full path of a folder on this computer.",
            path.escape_debug()
        ));
    }
    let real = Path::new(path).canonicalize().ok().filter(|p| p.is_dir());
    let real = real.ok_or_else(|| format!("There is no folder {path}."))?;
    if !lock::can_open(&real) {
        return Err(format!("{path} {TOO_MUCH}"));
    }
    let shown = real.to_str().ok_or("The path is not Unicode.")?;
    // Windows writes real paths as `\\?\C:\…`.
    let shown = shown.strip_prefix(r"\\?\").unwrap_or(shown);
    if shown.chars().any(manifest::hidden) || shown.starts_with("UNC\\") {
        return Err(format!("{path} leads to a folder that cannot be used."));
    }
    Ok(shown.into())
}

impl Workbench {
    /// The user agreed to the folders Claude suggested.
    pub(super) fn give_folders(
        &mut self,
        name: &str,
        folders: Vec<(String, PathBuf)>,
    ) -> Result<(), String> {
        self.change_programs(|list| {
            let program = list.iter_mut().find(|s| s.name == name);
            let program = program.ok_or("The program is no longer in the list.")?;
            for (id, folder) in folders {
                check_name(program, &id)?;
                program.folders.insert(id, folder);
            }
            Ok(())
        })
    }

    /// The program asks for a folder: the user picks one, or none.
    pub(super) fn pick_pane_folder(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self.panes.running.as_ref().map(|r| r.spec.name.clone()) else {
            return;
        };
        let program = self.panes.programs.find(&name);
        let program = program.ok_or("Only a program in the list can have folders.".to_string());
        if let Err(text) = program.and_then(|p| check_name(p, &id)) {
            self.panes.send(ToProgram::Error { text });
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(format!("Choose a folder it may read: {id}").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await.ok().and_then(Result::ok).flatten();
            let Some(folder) = picked.and_then(|l| l.into_iter().next()) else {
                return;
            };
            let asked = folder.clone();
            let fits = cx.background_spawn(async move { lock::can_open(&asked) });
            let fits = fits.await;
            this.update_in(cx, |this, window, cx| {
                if fits {
                    this.set_pane_folder(&name, id, Some(folder), window, cx);
                } else {
                    let text = format!("This folder {TOO_MUCH}");
                    this.panes.send(ToProgram::Error { text });
                }
            })
            .ok();
        })
        .detach();
    }

    /// Gives a program a folder or takes it away. What a program can read is settled when it starts,
    /// so one that runs is started again.
    pub(super) fn set_pane_folder(
        &mut self,
        name: &str,
        id: String,
        folder: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let done = self.change_programs(|list| {
            if let Some(s) = list.iter_mut().find(|s| s.name == name) {
                match folder {
                    Some(folder) => s.folders.insert(id, folder),
                    None => s.folders.remove(&id),
                };
            }
            Ok(())
        });
        let worked = done.is_ok();
        self.panes.programs.notice = done.err().unwrap_or_default();
        if worked && self.program_runs(name) {
            self.restart_pane(window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_script_brings_its_folder() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let command = |args: &[&str]| -> Vec<String> {
            let args = args.iter().map(|a| a.to_string());
            std::iter::once("/bin/python".to_string())
                .chain(args)
                .collect()
        };
        let file = here.join("Cargo.toml");
        let (file, dir) = (file.to_str().unwrap(), here.join("src"));
        let given = command(&["-B", file, "x.py", dir.to_str().unwrap()]);
        assert_eq!(named(&given).collect::<Vec<_>>(), [here, &dir]);
    }

    fn lab() -> Saved {
        Saved {
            name: "lab".into(),
            title: "Lab".into(),
            source: Source::Command(Vec::new()),
            on: false,
            approved: None,
            project: None,
            folders: Default::default(),
        }
    }

    #[core::prelude::v1::test]
    fn claude_suggests_real_folders_only() {
        let temp = std::env::temp_dir().join(format!("sennit-suggest-{}", std::process::id()));
        let (data, file) = (temp.join("data"), temp.join("file"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(&file, "").unwrap();
        let ask = |program: &Saved, path: &str| {
            suggested(program, vec![("Market data".into(), path.into())])
        };
        let mut program = lab();
        // Shown as it is, not by the way it was written.
        let around = temp.join("data").join("..").join("data");
        let new = ask(&program, around.to_str().unwrap()).unwrap();
        let [(id, folder)] = &new[..] else {
            panic!("{new:?}");
        };
        assert_eq!(id, "Market data");
        assert!(folder.is_absolute() && folder.ends_with("data"));
        assert!(!folder.to_str().unwrap().contains(".."));
        assert!(!folder.to_str().unwrap().starts_with(r"\\"));
        // Nothing to ask about when it has it.
        program.folders.insert(id.clone(), folder.clone());
        assert_eq!(ask(&program, data.to_str().unwrap()), Ok(vec![]));

        let root = temp.ancestors().last().unwrap();
        let gone = temp.join("gone");
        for bad in [root, &file, &gone, Path::new("data"), Path::new("")] {
            assert!(ask(&program, bad.to_str().unwrap()).is_err(), "{bad:?}");
        }
        for bad in [r"\\server\share", "//server/share", "/a\u{202e}b"] {
            let why = ask(&program, bad).unwrap_err();
            assert!(why.contains("not the full path") && !why.contains('\u{202e}'));
        }
        assert!(suggested(&program, vec![("".into(), data.to_str().unwrap().into())]).is_err());
        let many = (0..=MOST).map(|i| (i.to_string(), data.to_str().unwrap().to_owned()));
        assert!(suggested(&lab(), many.collect()).is_err());
        std::fs::remove_dir_all(&temp).unwrap();
    }

    #[core::prelude::v1::test]
    fn names_of_folders_can_be_read() {
        let mut program = lab();
        assert!(check_name(&program, "Market data").is_ok());
        for bad in ["", " ", "a\u{202e}b", "a\nb", &"x".repeat(MAX_NAME + 1)] {
            assert!(check_name(&program, bad).is_err(), "{bad:?}");
        }
        for i in 0..MOST {
            program.folders.insert(i.to_string(), "/x".into());
        }
        assert!(check_name(&program, "one more").is_err());
        assert!(check_name(&program, "3").is_ok());
    }
}
