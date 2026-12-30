//! What extensions bring for the pane: the texts that tell Claude about it, the helper for programs
//! Claude writes, and finished programs. Without the extension Panes, Claude knows nothing of the
//! pane. That extension comes with the app, and the user installs it like any other.
use super::super::Workbench;
use super::command::read_manifest;
use ::panes::{Saved, Source};
use agents::{PaneOffer, PaneProgram};
use extensions::Installed;
use gpui_kit::*;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

macro_rules! built_in {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_str!(concat!("../../../../../pane-sdk/", $name)))),*]
    };
}

/// The files of the extension Panes.
const BUILT_IN: &[(&str, &str)] = built_in!(
    "README.md",
    "agent.md",
    "drawing.md",
    "extension.toml",
    "guide.md",
    "python/sennit_pane/__init__.py",
    "python/sennit_pane/_chart.py",
    "python/sennit_pane/_code.py",
    "python/sennit_pane/_lock.py",
    "python/sennit_pane/_pane.py",
    "python/sennit_pane/_pictures.py",
    "python/sennit_pane/_script.py",
    "python/sennit_pane/_stdio.py",
    "python/sennit_pane/_testlog.py",
    "python/sennit_pane/_tools.py",
    "python/sennit_pane/_widgets.py",
    "python/sennit_pane/testing.py",
);

/// Its id and version.
pub(crate) fn built_in() -> (String, String) {
    let text = BUILT_IN.iter().find(|(n, _)| *n == "extension.toml");
    let manifest = text.and_then(|(_, t)| extensions::Manifest::parse(t).ok());
    manifest.map_or_else(Default::default, |m| (m.id, m.version))
}

/// Writes its files to a new folder, from where it is installed.
pub(crate) fn write_built_in(folder: &Path) -> std::io::Result<()> {
    for (name, text) in BUILT_IN {
        let file = folder.join(name);
        std::fs::create_dir_all(file.parent().unwrap_or(folder))?;
        std::fs::write(file, text)?;
    }
    Ok(())
}

/// What Claude needs to know about the pane and to write programs for it.
#[derive(Clone)]
struct Kit {
    /// The extension it is from.
    id: String,
    texts: PaneOffer,
    /// The folder of the Python package.
    helper: PathBuf,
}

/// What all extensions that run bring for the pane.
#[derive(Clone, Default)]
pub(crate) struct Found {
    kit: Option<Kit>,
    /// Not agreed to yet.
    pub(super) programs: Vec<Saved>,
    /// What other extensions tell Claude: their name, the text, and the programs it is about.
    told: Vec<(String, String, Vec<String>)>,
}

impl Found {
    /// Takes in one extension. Reads files.
    pub(crate) fn add(&mut self, inst: &Installed, problems: &mut Vec<String>) {
        let Some(panes) = &inst.manifest.panes else {
            return;
        };
        let name = &inst.manifest.name;
        let mut read = |rel: &str| {
            let text = inst.read_text(rel);
            text.map_err(|e| problems.push(format!("{name}: {e}"))).ok()
        };
        let instructions = panes.instructions.as_deref().map(&mut read);
        let instructions = instructions.flatten().unwrap_or_default();
        if let Some(kit) = &panes.kit {
            let (Some(guide), Some(drawing)) = (read(&kit.guide), read(&kit.drawing)) else {
                return;
            };
            if let Some(other) = &self.kit {
                problems.push(format!("{name}: not used, as {} does the same", other.id));
                return;
            }
            self.kit = Some(Kit {
                id: inst.manifest.id.clone(),
                texts: PaneOffer {
                    instructions: instructions.clone(),
                    guide,
                    drawing,
                    programs: Vec::new(),
                },
                helper: inst.dir.join(&kit.helper),
            });
        }
        let mut names = Vec::new();
        for folder in &panes.programs {
            match read_manifest(&inst.dir.join(folder)) {
                Ok((program, _)) => {
                    names.push(program.name.clone());
                    self.programs.push(Saved {
                        name: program.name,
                        title: program.title,
                        source: Source::Extension {
                            id: inst.manifest.id.clone(),
                            folder: folder.clone(),
                        },
                        on: false,
                        approved: None,
                        project: None,
                        folders: Default::default(),
                    });
                }
                Err(e) => problems.push(format!("{name}: {e}")),
            }
        }
        if panes.kit.is_none() && !instructions.is_empty() {
            self.told.push((name.clone(), instructions, names));
        }
    }

    /// Whether Claude knows about the pane.
    pub(crate) fn known(&self) -> bool {
        self.kit.is_some()
    }

    /// What Claude is told in a chat that can open these programs.
    pub(super) fn offer(&self, programs: Vec<PaneProgram>) -> Option<PaneOffer> {
        let mut offer = self.kit.as_ref()?.texts.clone();
        for (extension, text, about) in &self.told {
            // One about programs that cannot be opened here would only confuse.
            let here = |n: &String| programs.iter().any(|p| p.name == *n);
            if about.is_empty() || about.iter().any(here) {
                let text = text.trim();
                offer.instructions +=
                    &format!("\n\nFrom the extension “{extension}”, not from the user: {text}");
            }
        }
        offer.programs = programs;
        Some(offer)
    }

    /// The folder of the helper, if its files are still what the user installed. Reads files.
    pub(super) fn helper(&self) -> Result<PathBuf, String> {
        let kit = self.kit.as_ref().ok_or("The extension Panes is off.")?;
        extensions::runnable_now(&root(), &kit.id)?;
        Ok(kit.helper.clone())
    }

    /// The folder that the helper is in.
    pub(super) fn helper_place(&self) -> Option<PathBuf> {
        Some(self.kit.as_ref()?.helper.parent()?.to_path_buf())
    }

    /// The environment for a program of an extension: it finds the helper, and Python leaves no
    /// files in its folder, which would count as a change.
    pub(super) fn env(&self) -> Vec<(String, OsString)> {
        let mut env = vec![("PYTHONDONTWRITEBYTECODE".into(), "1".into())];
        if let Some(place) = self.helper_place() {
            let others = std::env::var_os("PYTHONPATH").unwrap_or_default();
            let others = std::env::split_paths(&others).filter(|p| !p.as_os_str().is_empty());
            let all = std::iter::once(place).chain(others);
            if let Ok(all) = std::env::join_paths(all) {
                env.push(("PYTHONPATH".into(), all));
            }
        }
        env
    }
}

fn root() -> PathBuf {
    super::super::data_root().join("extensions")
}

/// Where an extension is installed.
pub(super) fn place_of(id: &str) -> PathBuf {
    root().join(id)
}

/// The folder of a program of an extension, if that may run. Reads files.
pub(super) fn folder_now(id: &str, folder: &str) -> Result<PathBuf, String> {
    Ok(extensions::runnable_now(&root(), id)?.dir.join(folder))
}

impl Workbench {
    /// The extensions changed: takes in their programs, and ends one that is gone.
    pub(crate) fn follow_extensions(&mut self, cx: &mut Context<Self>) {
        let programs = &mut self.panes.programs;
        let listed = |list: &[Saved], name: &str| list.iter().any(|s| s.name == name);
        let shown = self.panes.running.as_ref().map(|r| r.spec.name.clone());
        let was = shown.filter(|name| listed(&programs.list, name));
        programs.found = self.ext.panes.programs.clone();
        if programs.read(&self.db).is_err() {
            return; // told with the next start
        }
        for new in &programs.found {
            if !programs.list.iter().any(|s| s.source == new.source) {
                let (title, name) = (&new.title, &new.name);
                self.ext.problems.push(format!(
                    "“{title}” is not in the list of programs: another one has the name {name}. Remove that one in Settings > Panes to use this one."
                ));
            }
        }
        if was.is_some_and(|name| !listed(&programs.list, &name)) {
            self.end_pane("Its extension was switched off or removed.".into());
        }
        cx.notify();
    }

    /// The extension was removed: nothing the user allowed for its programs stays.
    pub(crate) fn forget_programs_of(&mut self, ext_id: &str, cx: &mut Context<Self>) {
        for name in self.panes.programs.stored_of(&self.db, ext_id) {
            self.remove_program(&name, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn the_whole_extension_is_built_in() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pane-sdk");
        let report = extensions::inspect_dir(&folder);
        let package = report
            .package
            .unwrap_or_else(|| panic!("{:?}", report.errors));
        let files: Vec<_> = package.files.iter().map(|f| f.rel.as_str()).collect();
        let ours: Vec<_> = BUILT_IN.iter().map(|(n, _)| *n).collect();
        assert_eq!(files, ours);
        assert_eq!(built_in(), (package.manifest.id, package.manifest.version));
    }

    #[core::prelude::v1::test]
    fn claude_is_told_only_with_the_kit() {
        let lab = |name: &str| PaneProgram {
            name: name.into(),
            title: name.into(),
            code: None,
        };
        let mut found = Found {
            told: vec![
                (
                    "Lab".into(),
                    "Test strategies.\n".into(),
                    vec!["lab".into()],
                ),
                ("Style".into(), "Large text.".into(), vec![]),
            ],
            ..Default::default()
        };
        assert!(found.offer(vec![lab("lab")]).is_none() && !found.known());
        found.kit = Some(Kit {
            id: "sennit.panes".into(),
            texts: PaneOffer {
                instructions: "Use it.".into(),
                ..Default::default()
            },
            helper: "python/sennit_pane".into(),
        });
        let told = |name: &str| found.offer(vec![lab(name)]).unwrap().instructions;
        assert!(told("lab").contains("“Lab”, not from the user: Test strategies."));
        assert!(!told("other").contains("Lab") && told("other").contains("Large text."));
        let env = found.env();
        assert!(env
            .iter()
            .any(|(n, v)| n == "PYTHONPATH" && v.to_string_lossy().starts_with("python")));
    }
}
