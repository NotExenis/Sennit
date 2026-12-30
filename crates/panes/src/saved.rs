//! The user's list of pane programs. The app stores it as text; nothing is read or written here.
use crate::manifest::{check_name, ManifestError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Where a program comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// A folder with a `pane.toml`, which names the command.
    Folder(PathBuf),
    /// A command the user typed: the program and its arguments.
    Command(Vec<String>),
    /// An extension brings it, in a folder with a `pane.toml`.
    Extension { id: String, folder: String },
}

/// A program in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub name: String,
    pub title: String,
    pub source: Source,
    pub on: bool,
    /// The command the user agreed to, as it was shown.
    #[serde(default)]
    pub approved: Option<Vec<String>>,
    /// The project Claude wrote it for. In others Claude is not told about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The folders the user picked for it to read, by the names it gave them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub folders: BTreeMap<String, PathBuf>,
}

impl Saved {
    /// Whether this command may run without asking. `command` is what would run now: for a
    /// folder, what [`crate::Manifest::command`] gives.
    pub fn is_approved(&self, command: &[String]) -> bool {
        self.approved.as_deref() == Some(command)
    }
}

/// Adds a program at the end of the list.
pub fn add(list: &mut Vec<Saved>, new: Saved) -> Result<(), ManifestError> {
    check_name(&new.name)?;
    // Their data folders would be the same on Windows and macOS.
    if list.iter().any(|s| s.name.eq_ignore_ascii_case(&new.name)) {
        return Err(ManifestError::NameTaken(new.name));
    }
    list.push(new);
    Ok(())
}

/// Puts in the programs that the extensions bring now. Those of an extension that is off or gone are
/// kept, so that the user's yes counts again when it is back; [`usable`] leaves them out.
pub fn add_found(list: &mut Vec<Saved>, found: &[Saved]) {
    for new in found {
        if !list.iter().any(|s| s.source == new.source) {
            // If the name is taken, it has no place in the list.
            let _ = add(list, new.clone());
        }
    }
}

/// Whether a program can be opened, given what the extensions bring now.
pub fn usable(program: &Saved, found: &[Saved]) -> bool {
    !matches!(program.source, Source::Extension { .. })
        || found.iter().any(|f| f.source == program.source)
}

/// Changes a program in the list, which was `was` when the user began. Returns whether it has
/// another command now: what was allowed for its tools was for the one before.
pub fn change(list: &mut [Saved], was: &Saved, new: Saved) -> Result<bool, String> {
    let old = list
        .iter_mut()
        .find(|s| s.name == was.name)
        .ok_or_else(|| format!("“{}” is no longer in the list.", was.title))?;
    // The switch may have been used in the meantime.
    let on = old.on;
    if *old != (Saved { on, ..was.clone() }) {
        return Err(format!(
            "“{}” was changed in another window. Look at it again.",
            was.title
        ));
    }
    let changed = old.approved != new.approved || old.source != new.source;
    *old = Saved { on, ..new };
    Ok(changed)
}

/// The list as it was stored, and the entries that cannot be used. They are kept as they are.
pub fn read(text: &str) -> (Vec<Saved>, Vec<Value>) {
    let entries = match serde_json::from_str(text) {
        Ok(Value::Array(entries)) => entries,
        _ if text.trim().is_empty() => vec![],
        _ => return (vec![], vec![Value::String(text.into())]),
    };
    let (mut list, mut unread) = (vec![], vec![]);
    for entry in entries {
        let read = serde_json::from_value::<Saved>(entry.clone()).ok();
        if read.and_then(|s| add(&mut list, s).ok()).is_none() {
            unread.push(entry);
        }
    }
    (list, unread)
}

pub fn write(list: &[Saved], unread: &[Value]) -> Result<String, ManifestError> {
    let mut entries = vec![];
    for s in list {
        // Fails for a folder whose name is not Unicode.
        entries.push(serde_json::to_value(s).map_err(|_| ManifestError::Folder)?);
    }
    entries.extend_from_slice(unread);
    Ok(Value::Array(entries).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(name: &str, source: Source) -> Saved {
        Saved {
            name: name.into(),
            title: "ML tutor".into(),
            source,
            on: true,
            approved: None,
            project: None,
            folders: Default::default(),
        }
    }

    #[test]
    fn programs_of_extensions_come_and_go() {
        let lab = |id: &str| {
            let (id, folder) = (id.into(), "lab".into());
            let new = saved("lab", Source::Extension { id, folder });
            Saved { on: false, ..new }
        };
        let mut list = vec![saved("tutor", Source::Folder("panes/tutor".into()))];
        add_found(&mut list, &[lab("acme.lab")]);
        assert_eq!(list.len(), 2);
        list[1].approved = Some(vec!["lab".into()]);
        // The yes stays while it is off.
        assert!(!usable(&list[1], &[]) && usable(&list[0], &[]));
        let (mut list, _) = read(&write(&list, &[]).unwrap());
        add_found(&mut list, &[lab("acme.lab")]);
        assert!(list.len() == 2 && list[1].approved.is_some());
        assert!(usable(&list[1], &[lab("acme.lab")]));
        // Another extension cannot take the place of one the user knows.
        add_found(&mut list, &[lab("other.lab")]);
        assert_eq!(list.len(), 2);
        assert!(!usable(&list[1], &[lab("other.lab")]));
    }

    #[test]
    fn the_list_survives_being_stored() {
        let mut list = vec![];
        let mut tutor = saved("tutor", Source::Folder("panes/tutor".into()));
        tutor.approved = Some(vec!["tutor".into()]);
        add(&mut list, tutor).unwrap();
        add(
            &mut list,
            saved("map", Source::Command(vec!["python".into(), "a b".into()])),
        )
        .unwrap();
        let text = write(&list, &[]).unwrap();
        assert!(
            text.contains(r#""source":{"folder":"panes/tutor"}"#),
            "{text}"
        );
        assert_eq!(read(&text), (list, vec![]));
        assert_eq!(read(""), (vec![], vec![]));
    }

    #[test]
    fn a_changed_command_is_noticed() {
        let words = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let mut s = saved("tutor", Source::Folder("tutor".into()));
        assert!(!s.is_approved(&[]));
        assert!(!s.is_approved(&words("python tutor.py")));
        s.approved = Some(words("python tutor.py"));
        assert!(s.is_approved(&words("python tutor.py")));
        assert!(!s.is_approved(&words("python tutor.py --all")));
        assert!(!s.is_approved(&["python tutor.py".into()]));
    }

    #[test]
    fn names_are_used_once() {
        let new = |name| saved(name, Source::Command(vec!["a".into()]));
        let mut list = vec![new("tutor")];
        assert_eq!(
            add(&mut list, new("Tutor")),
            Err(ManifestError::NameTaken("Tutor".into()))
        );
        assert!(add(&mut list, new("a__b")).is_err());
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn a_broken_entry_does_not_lose_the_rest() {
        let new = |name| saved(name, Source::Command(vec!["a".into()]));
        let list = vec![new("a"), new("b")];
        let mut entries: Vec<Value> = serde_json::from_str(&write(&list, &[]).unwrap()).unwrap();
        let broken = serde_json::json!({"name": "new", "source": {"web": "x"}});
        entries.insert(1, broken.clone());
        // The same name twice would give one program the approval of another.
        entries.push(entries[0].clone());
        let (got, unread) = read(&Value::Array(entries).to_string());
        assert_eq!(got, list);
        assert_eq!(unread.len(), 2);
        // What could not be read is still there after the next change.
        let again = read(&write(&got[..1], &unread[..1]).unwrap());
        assert_eq!(again, (list[..1].to_vec(), vec![broken]));

        let (got, unread) = read("[{");
        assert!(got.is_empty());
        assert!(write(&got, &unread).unwrap().contains("[{"));
    }

    #[test]
    fn only_what_the_user_looked_at_is_changed() {
        let mut was = saved("tutor", Source::Command(vec!["a".into()]));
        was.approved = Some(vec!["a".into()]);
        let mut list = vec![was.clone()];
        let renamed = Saved {
            title: "Teacher".into(),
            ..was.clone()
        };
        assert_eq!(change(&mut list, &was, renamed.clone()), Ok(false));
        // Another window did that; this one still has the old entry in view.
        let mut other = was.clone();
        other.approved = Some(vec!["b".into()]);
        assert!(change(&mut list, &was, other.clone()).is_err());
        assert_eq!(list, std::slice::from_ref(&renamed));
        // The switch does not count, and stays as it is now.
        list[0].on = false;
        assert_eq!(change(&mut list, &renamed, other.clone()), Ok(true));
        assert_eq!(list, [Saved { on: false, ..other }]);
        list.clear();
        assert!(change(&mut list, &was, was.clone()).is_err());
        assert!(list.is_empty());
    }
}
