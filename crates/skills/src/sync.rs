//! Installing skills into an account's config dir.
//!
//! Safety rules: only folders carrying our marker file are ever changed or removed;
//! a skill the user created (or edited) is left alone; anything the CLI manages
//! itself (like `skills/synced`) is never touched.
use crate::{content_hash, Skill};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

const MARKER: &str = ".sennit-skill";
/// The marker file from before the app was renamed; skills carrying it are ours too.
const OLD_MARKER: &str = ".claude-ide-skill";
const SKILL_FILE: &str = "SKILL.md";

#[derive(Debug, Default, Clone, PartialEq)]
pub struct SyncReport {
    pub installed: Vec<String>,
    pub updated: Vec<String>,
    pub removed: Vec<String>,
    /// Skills not touched, with the reason.
    pub skipped: Vec<(String, String)>,
}

fn read_marker(dir: &Path) -> Option<String> {
    let text = fs::read_to_string(dir.join(MARKER))
        .or_else(|_| fs::read_to_string(dir.join(OLD_MARKER)))
        .ok()?;
    let mut lines = text.lines();
    if !matches!(lines.next()?, "sennit-skill" | "claude-ide-skill") {
        return None;
    }
    lines
        .find_map(|l| l.strip_prefix("hash="))
        .map(str::to_string)
}

fn write_marker(dir: &Path, hash: &str) -> io::Result<()> {
    write_atomic(&dir.join(MARKER), &format!("sennit-skill\nhash={hash}\n"))
}

fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp-sennit");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Makes `<config_dir>/skills` contain exactly the `wanted` skills among those this
/// app installed. Returns what changed.
pub fn sync_account(config_dir: &Path, wanted: &[&Skill]) -> io::Result<SyncReport> {
    let skills_dir = config_dir.join("skills");
    fs::create_dir_all(&skills_dir)?;
    let mut report = SyncReport::default();
    let wanted_names: HashSet<&str> = wanted.iter().map(|s| s.name.as_str()).collect();

    for skill in wanted {
        let dir = skills_dir.join(&skill.name);
        let new_hash = content_hash(&skill.content);
        if let Ok(meta) = fs::symlink_metadata(&dir) {
            if meta.file_type().is_symlink() {
                report
                    .skipped
                    .push((skill.name.clone(), "is a symlink".into()));
                continue;
            }
            let Some(marker_hash) = read_marker(&dir) else {
                report.skipped.push((
                    skill.name.clone(),
                    "a skill with this name already exists (not installed by Sennit)".into(),
                ));
                continue;
            };
            let current = fs::read_to_string(dir.join(SKILL_FILE)).ok();
            if current.as_deref().map(content_hash).as_deref() != Some(marker_hash.as_str()) {
                report
                    .skipped
                    .push((skill.name.clone(), "edited locally, not overwritten".into()));
                continue;
            }
            if marker_hash != new_hash {
                write_atomic(&dir.join(SKILL_FILE), &skill.content)?;
                write_marker(&dir, &new_hash)?;
                report.updated.push(skill.name.clone());
            }
        } else {
            fs::create_dir_all(&dir)?;
            write_atomic(&dir.join(SKILL_FILE), &skill.content)?;
            write_marker(&dir, &new_hash)?;
            report.installed.push(skill.name.clone());
        }
    }

    // Remove skills we installed earlier that are no longer wanted.
    for entry in fs::read_dir(&skills_dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() || wanted_names.contains(name.as_str()) {
            continue;
        }
        let Some(marker_hash) = read_marker(&path) else {
            continue; // not ours
        };
        let current = fs::read_to_string(path.join(SKILL_FILE)).ok();
        if current.as_deref().map(content_hash).as_deref() == Some(marker_hash.as_str()) {
            fs::remove_dir_all(&path)?;
            report.removed.push(name);
        } else {
            report
                .skipped
                .push((name, "edited locally, left in place".into()));
        }
    }
    report.installed.sort();
    report.updated.sort();
    report.removed.sort();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_skill, Source};
    use std::path::PathBuf;

    fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sennit-skills-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn skill(name: &str, body: &str) -> Skill {
        parse_skill(
            &format!("---\nname: {name}\ndescription: Use when testing.\n---\n{body}\n"),
            Source::Bundled,
        )
        .unwrap()
    }

    #[test]
    fn skills_from_before_the_rename_are_still_ours() {
        let d = tempdir("oldmark");
        let skill = |text: &str| {
            let md = format!("---\nname: a-skill\ndescription: d\n---\n{text}");
            parse_skill(&md, Source::Bundled).unwrap()
        };
        let (one, two) = (skill("one"), skill("two"));
        sync_account(&d, &[&one]).unwrap();
        let dir = d.join("skills/a-skill");
        let mark = fs::read_to_string(dir.join(MARKER)).unwrap();
        fs::rename(dir.join(MARKER), dir.join(OLD_MARKER)).unwrap();
        let old = mark.replace("sennit-skill", "claude-ide-skill");
        fs::write(dir.join(OLD_MARKER), old).unwrap();
        assert_eq!(sync_account(&d, &[&two]).unwrap().updated, ["a-skill"]);
        assert_eq!(sync_account(&d, &[]).unwrap().removed, ["a-skill"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn installs_updates_and_removes_only_its_own() {
        let cfg = tempdir("sync");
        // Things we must never touch.
        fs::create_dir_all(cfg.join("skills/synced/abc")).unwrap();
        fs::create_dir_all(cfg.join("skills/mine")).unwrap();
        fs::write(cfg.join("skills/mine/SKILL.md"), "user skill").unwrap();

        let a = skill("alpha", "v1");
        let b = skill("beta", "v1");
        let r = sync_account(&cfg, &[&a, &b]).unwrap();
        assert_eq!(r.installed, ["alpha", "beta"]);
        assert!(cfg.join("skills/alpha/SKILL.md").exists());

        // Unchanged: nothing happens.
        let r = sync_account(&cfg, &[&a, &b]).unwrap();
        assert_eq!(r, SyncReport::default());

        // New content updates; dropped skill is removed.
        let a2 = skill("alpha", "v2");
        let r = sync_account(&cfg, &[&a2]).unwrap();
        assert_eq!(r.updated, ["alpha"]);
        assert_eq!(r.removed, ["beta"]);
        assert!(!cfg.join("skills/beta").exists());
        assert!(fs::read_to_string(cfg.join("skills/alpha/SKILL.md"))
            .unwrap()
            .contains("v2"));

        // Foreign and CLI-managed folders are untouched.
        assert!(cfg.join("skills/synced/abc").exists());
        assert_eq!(
            fs::read_to_string(cfg.join("skills/mine/SKILL.md")).unwrap(),
            "user skill"
        );
        let r = sync_account(&cfg, &[]).unwrap();
        assert_eq!(r.removed, ["alpha"]);
        assert!(cfg.join("skills/mine").exists() && cfg.join("skills/synced").exists());
    }

    #[test]
    fn never_overwrites_user_skills_or_local_edits() {
        let cfg = tempdir("conflict");
        fs::create_dir_all(cfg.join("skills/alpha")).unwrap();
        fs::write(cfg.join("skills/alpha/SKILL.md"), "the user's own alpha").unwrap();
        let a = skill("alpha", "ours");
        let r = sync_account(&cfg, &[&a]).unwrap();
        assert!(r.installed.is_empty());
        assert_eq!(r.skipped.len(), 1);
        assert_eq!(
            fs::read_to_string(cfg.join("skills/alpha/SKILL.md")).unwrap(),
            "the user's own alpha"
        );

        // Install, then the user edits it: we neither update nor remove it.
        let b = skill("beta", "ours");
        sync_account(&cfg, &[&b]).unwrap();
        fs::write(cfg.join("skills/beta/SKILL.md"), "edited by user").unwrap();
        let b2 = skill("beta", "newer");
        let r = sync_account(&cfg, &[&b2]).unwrap();
        assert_eq!(r.skipped[0].0, "beta");
        let r = sync_account(&cfg, &[]).unwrap();
        assert!(r.removed.is_empty());
        assert_eq!(
            fs::read_to_string(cfg.join("skills/beta/SKILL.md")).unwrap(),
            "edited by user"
        );
    }
}
