//! The user's own skills: importing from a folder and the on-disk library.
use crate::{parse_skill, validate_name, Skill, SkillError, Source, MAX_SKILL_BYTES};
use std::fs;
use std::io;
use std::path::Path;

/// Reads and validates `<dir>/SKILL.md`. Only that file is imported: scripts or other
/// files in the folder are deliberately left behind.
pub fn import_folder(dir: &Path) -> Result<Skill, SkillError> {
    let file = dir.join("SKILL.md");
    let meta = fs::metadata(&file).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => SkillError::NoSkillFile,
        _ => SkillError::Io(e),
    })?;
    if meta.len() as usize > MAX_SKILL_BYTES {
        return Err(SkillError::TooLarge);
    }
    let text = fs::read_to_string(&file)?;
    parse_skill(&text, Source::Imported)
}

/// Stores an imported skill in the library folder (`<library>/<name>/SKILL.md`).
pub fn save_to_library(library: &Path, skill: &Skill) -> io::Result<()> {
    validate_name(&skill.name)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
    let dir = library.join(&skill.name);
    fs::create_dir_all(&dir)?;
    let tmp = dir.join("SKILL.md.tmp");
    fs::write(&tmp, &skill.content)?;
    fs::rename(&tmp, dir.join("SKILL.md"))
}

/// Remembers where an imported skill came from (a git URL), next to its `SKILL.md`.
pub fn save_source(library: &Path, name: &str, url: &str) -> io::Result<()> {
    validate_name(name).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
    fs::write(library.join(name).join("SOURCE"), url)
}

/// The git URL an imported skill was fetched from, if known.
pub fn read_source(library: &Path, name: &str) -> Option<String> {
    let url = fs::read_to_string(library.join(name).join("SOURCE")).ok()?;
    let url = url.trim();
    (!url.is_empty()).then(|| url.to_string())
}

/// Loads every valid skill in the library folder, sorted by name. Invalid ones are skipped.
pub fn load_library(library: &Path) -> Vec<Skill> {
    let Ok(rd) = fs::read_dir(library) else {
        return Vec::new();
    };
    let mut out: Vec<Skill> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|e| import_folder(&e.path()).ok())
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Removes an imported skill from the library.
pub fn remove_from_library(library: &Path, name: &str) -> io::Result<()> {
    validate_name(name).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
    let dir = library.join(name);
    if dir.is_dir() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sennit-import-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn import_save_load_remove_roundtrip() {
        let src = tempdir("src");
        let lib = tempdir("lib");
        assert!(matches!(import_folder(&src), Err(SkillError::NoSkillFile)));
        fs::write(
            src.join("SKILL.md"),
            "---\nname: mine\ndescription: Use when mine.\n---\nbody",
        )
        .unwrap();
        fs::write(src.join("script.sh"), "echo should not be imported").unwrap();
        let skill = import_folder(&src).unwrap();
        assert_eq!(skill.source, Source::Imported);
        save_to_library(&lib, &skill).unwrap();
        assert!(
            !lib.join("mine/script.sh").exists(),
            "only SKILL.md is imported"
        );
        assert_eq!(load_library(&lib), vec![skill]);
        remove_from_library(&lib, "mine").unwrap();
        assert!(load_library(&lib).is_empty());
        assert!(remove_from_library(&lib, "../x").is_err());
    }

    #[test]
    fn invalid_skill_is_rejected_on_import() {
        let src = tempdir("bad");
        fs::write(src.join("SKILL.md"), "no frontmatter").unwrap();
        assert!(import_folder(&src).is_err());
    }
}
