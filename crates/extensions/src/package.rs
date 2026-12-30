//! Looking inside an extension folder before anything is installed: every check lives
//! here, and the review screen shows what it found.
use crate::manifest::{plain_text, relative_name_ok, Manifest};
use crate::wasm::{self, ModuleInfo};
use crate::{snippets, theme};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const MANIFEST_FILE: &str = "extension.toml";
const MAX_FILES: usize = 200;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TEXT_FILE_BYTES: u64 = 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024;
const MAX_DEPTH: usize = 6;
/// The most of a text that Claude is told with every chat, and of one it reads when it needs it.
const MAX_INSTRUCTIONS: usize = 8 * 1024;
const MAX_GUIDE: usize = 64 * 1024;
/// What starts a program for the pane, in its folder.
const PANE_FILE: &str = "pane.toml";

/// File types an extension may contain: data and a WASM module, never scripts or programs.
const ALLOWED_EXTENSIONS: &[&str] = &["toml", "json", "md", "txt", "wasm"];
/// What the folders of `[panes]` may contain too: scripts, which anyone can read. Never an
/// executable or a library.
const PANE_EXTENSIONS: &[&str] = &["py", "js", "csv"];
const ALLOWED_NAMES: &[&str] = &["LICENSE", "NOTICE", "README"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// Path relative to the extension folder, with `/` separators.
    pub rel: String,
    pub size: u64,
}

/// An extension folder that passed every check.
#[derive(Debug, Clone)]
pub struct Package {
    pub dir: PathBuf,
    pub manifest: Manifest,
    pub files: Vec<FileEntry>,
    pub total_size: u64,
    /// SHA-256 over every file (names and contents), as hex.
    pub hash: String,
    pub module: Option<ModuleInfo>,
    pub theme_names: Vec<String>,
    pub snippet_count: usize,
    /// What Claude is told in every chat that has the pane.
    pub instructions: Option<String>,
}

/// What looking at a folder found: a package if it is acceptable, the problems if not.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub package: Option<Package>,
    /// Problems that block installing.
    pub errors: Vec<String>,
    /// Things worth knowing that do not block.
    pub warnings: Vec<String>,
}

/// Why a file of this type may not be there.
fn check_file_type(rel: &str, manifest: &Manifest) -> Result<(), String> {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let end = name.rsplit_once('.').map_or("", |(_, end)| end);
    let mut folders = manifest.panes.iter().flat_map(|p| p.whole_folders());
    let of_pane = folders.any(|f| {
        rel.strip_prefix(f.as_str())
            .is_some_and(|r| r.starts_with('/'))
    });
    if ALLOWED_NAMES.contains(&name)
        || ALLOWED_EXTENSIONS.contains(&end)
        || (of_pane && PANE_EXTENSIONS.contains(&end))
    {
        return Ok(());
    }
    let more = if of_pane {
        ", or for the pane py, js and csv"
    } else {
        ""
    };
    Err(format!(
        "{rel}: this file type is not allowed (only toml, json, md, txt and wasm{more})"
    ))
}

/// Adds the files in a folder of the extension, except hidden ones and what Python leaves there.
fn files_in(dir: &Path, folder: &str, rels: &mut BTreeSet<String>, errors: &mut Vec<String>) {
    if folder.matches('/').count() >= MAX_DEPTH {
        errors.push(format!(
            "{folder}: folders nested deeper than {MAX_DEPTH} levels"
        ));
        return;
    }
    // A link could lead anywhere, also in a circle.
    let plain = std::fs::symlink_metadata(dir.join(folder)).is_ok_and(|m| m.is_dir());
    let entries = std::fs::read_dir(dir.join(folder)).ok().filter(|_| plain);
    let Some(entries) = entries else {
        errors.push(format!("{folder}: there is no such folder"));
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "__pycache__" {
            continue;
        }
        let rel = format!("{folder}/{name}");
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            files_in(dir, &rel, rels, errors);
        } else {
            rels.insert(rel);
        }
    }
}

/// The files of an extension folder, hidden entries skipped, in a stable order. Fails on
/// anything that is not allowed (symlinks, odd names, other file types, too much data).
fn collect_files(dir: &Path, manifest: &Manifest) -> Result<Vec<FileEntry>, Vec<String>> {
    let mut files = Vec::new();
    let mut errors = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    let mut total = 0u64;
    while let Some((d, depth)) = stack.pop() {
        let rd = match std::fs::read_dir(&d) {
            Ok(rd) => rd,
            Err(e) => {
                errors.push(format!("cannot read {}: {e}", d.display()));
                continue;
            }
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = e.path();
            let rel = path
                .strip_prefix(dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                errors.push(format!("{rel}: symbolic links are not allowed"));
            } else if meta.is_dir() {
                if depth + 1 > MAX_DEPTH {
                    errors.push(format!(
                        "{rel}: folders nested deeper than {MAX_DEPTH} levels"
                    ));
                } else {
                    stack.push((path, depth + 1));
                }
            } else if meta.is_file() {
                if !relative_name_ok(&rel) {
                    errors.push(format!(
                        "{rel}: file names may only use letters, digits, spaces and . _ -"
                    ));
                } else if let Err(e) = check_file_type(&rel, manifest) {
                    errors.push(e);
                } else {
                    let limit = if name.ends_with(".wasm") {
                        MAX_FILE_BYTES
                    } else {
                        MAX_TEXT_FILE_BYTES
                    };
                    if meta.len() > limit {
                        errors.push(format!("{rel}: larger than {} KB", limit / 1024));
                    }
                    total += meta.len();
                    files.push(FileEntry {
                        rel,
                        size: meta.len(),
                    });
                }
            } else {
                errors.push(format!("{rel}: not a regular file"));
            }
        }
    }
    if files.len() > MAX_FILES {
        errors.push(format!("more than {MAX_FILES} files"));
    }
    if total > MAX_TOTAL_BYTES {
        errors.push(format!(
            "more than {} MB in total",
            MAX_TOTAL_BYTES / 1024 / 1024
        ));
    }
    if errors.is_empty() {
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        Ok(files)
    } else {
        errors.sort();
        Err(errors)
    }
}

/// The files of a source folder that become the extension: the manifest, the files it
/// references, the folders of `[panes]` with everything in them, and top-level README / LICENSE /
/// NOTICE. Everything else in the folder
/// (source code, build files, other docs) is ignored: never copied, hashed or run.
/// Referenced files must be regular files of an allowed type and size.
fn select_files(dir: &Path, manifest: &Manifest) -> Result<Vec<FileEntry>, Vec<String>> {
    let mut rels: BTreeSet<String> = BTreeSet::new();
    let mut errors = Vec::new();
    rels.insert(MANIFEST_FILE.to_string());
    for t in &manifest.contributes.themes {
        rels.insert(t.file.clone());
    }
    for s in &manifest.contributes.snippets {
        rels.insert(s.file.clone());
    }
    if let Some(w) = &manifest.wasm {
        rels.insert(w.module.clone());
    }
    if let Some(p) = &manifest.panes {
        rels.extend(p.texts().cloned());
        for folder in p.whole_folders() {
            files_in(dir, folder, &mut rels, &mut errors);
        }
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let doc = ALLOWED_NAMES.iter().any(|n| name.starts_with(n));
            if doc && file_type_ok_doc(&name) && e.file_type().map(|t| t.is_file()).unwrap_or(false)
            {
                rels.insert(name);
            }
        }
    }
    if rels.len() > MAX_FILES {
        errors.push(format!("more than {MAX_FILES} files"));
    }
    let mut files = Vec::new();
    let mut total = 0u64;
    for rel in rels {
        if !relative_name_ok(&rel) {
            errors.push(format!(
                "{rel}: file names may only use letters, digits, spaces and . _ -"
            ));
            continue;
        }
        // The same limit `collect_files` applies when the installed copy is checked again,
        // or the extension would install and then always count as modified.
        if rel.matches('/').count() > MAX_DEPTH {
            errors.push(format!(
                "{rel}: folders nested deeper than {MAX_DEPTH} levels"
            ));
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(dir.join(&rel)) else {
            continue; // reported by the checks that need the file
        };
        if meta.file_type().is_symlink() {
            errors.push(format!("{rel}: symbolic links are not allowed"));
        } else if !meta.is_file() {
            errors.push(format!("{rel}: not a regular file"));
        } else if let Err(e) = check_file_type(&rel, manifest) {
            errors.push(e);
        } else {
            let limit = if rel.ends_with(".wasm") {
                MAX_FILE_BYTES
            } else {
                MAX_TEXT_FILE_BYTES
            };
            if meta.len() > limit {
                errors.push(format!("{rel}: larger than {} KB", limit / 1024));
            }
            total += meta.len();
            files.push(FileEntry {
                rel,
                size: meta.len(),
            });
        }
    }
    if total > MAX_TOTAL_BYTES {
        errors.push(format!(
            "more than {} MB in total",
            MAX_TOTAL_BYTES / 1024 / 1024
        ));
    }
    if errors.is_empty() {
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        Ok(files)
    } else {
        errors.sort();
        Err(errors)
    }
}

/// README.md, LICENSE, NOTICE.txt ...: a known name, optionally with an md or txt extension.
fn file_type_ok_doc(name: &str) -> bool {
    ALLOWED_NAMES.contains(&name)
        || name
            .rsplit_once('.')
            .is_some_and(|(stem, ext)| ALLOWED_NAMES.contains(&stem) && matches!(ext, "md" | "txt"))
}

/// SHA-256 over the file names and contents (in the order given), as lowercase hex.
pub fn hash_files(dir: &Path, files: &[FileEntry]) -> std::io::Result<String> {
    let mut h = Sha256::new();
    for f in files {
        h.update(f.rel.as_bytes());
        h.update([0]);
        h.update(f.size.to_le_bytes());
        h.update(std::fs::read(dir.join(&f.rel))?);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Recomputes the hash of an installed folder (used to detect tampering).
pub fn hash_dir(dir: &Path, manifest: &Manifest) -> Result<String, String> {
    let files = collect_files(dir, manifest).map_err(|e| e.join("; "))?;
    hash_files(dir, &files).map_err(|e| e.to_string())
}

fn read_text(dir: &Path, rel: &str) -> Result<String, String> {
    std::fs::read_to_string(dir.join(rel)).map_err(|e| format!("{rel}: {e}"))
}

/// A text for Claude. The user is shown what it is told, so nothing in it may be hidden.
fn read_for_claude(dir: &Path, rel: &str, most: usize) -> Result<String, String> {
    let text = read_text(dir, rel)?;
    if text.trim().is_empty() || text.len() > most {
        return Err(format!("{rel}: has to have 1 to {most} bytes"));
    }
    if !text.lines().all(|l| plain_text(&l.replace('\t', " "))) {
        return Err(format!("{rel}: has characters that cannot be seen"));
    }
    Ok(text)
}

/// The text Claude is told. Everything that is wrong in `[panes]` is added to `errors`.
fn check_panes(dir: &Path, manifest: &Manifest, errors: &mut Vec<String>) -> Option<String> {
    let panes = manifest.panes.as_ref()?;
    for folder in &panes.programs {
        if !dir.join(folder).join(PANE_FILE).is_file() {
            errors.push(format!("{folder}: there is no {PANE_FILE}"));
        }
    }
    if let Some(kit) = &panes.kit {
        if !dir.join(&kit.helper).join("__init__.py").is_file() {
            errors.push(format!("{}: this is not a Python package", kit.helper));
        }
        let texts = [&kit.guide, &kit.drawing].map(|rel| read_for_claude(dir, rel, MAX_GUIDE));
        errors.extend(texts.into_iter().filter_map(Result::err));
    }
    let text = read_for_claude(dir, panes.instructions.as_ref()?, MAX_INSTRUCTIONS);
    text.map_err(|e| errors.push(e)).ok()
}

/// Runs every install-time check on a folder.
pub fn inspect_dir(dir: &Path) -> Report {
    let mut r = Report::default();
    let manifest_path = dir.join(MANIFEST_FILE);
    let text = match std::fs::metadata(&manifest_path) {
        Ok(m) if m.len() <= 64 * 1024 => {
            std::fs::read_to_string(&manifest_path).map_err(|e| e.to_string())
        }
        Ok(_) => Err("extension.toml is larger than 64 KB".into()),
        Err(_) => Err(format!("no {MANIFEST_FILE} in that folder")),
    };
    let manifest = match text.map_err(|e| vec![e]).and_then(|t| Manifest::parse(&t)) {
        Ok(m) => m,
        Err(e) => {
            r.errors = e;
            return r;
        }
    };
    let files = match select_files(dir, &manifest) {
        Ok(f) => f,
        Err(e) => {
            r.errors = e;
            return r;
        }
    };
    let has = |rel: &str| files.iter().any(|f| f.rel == rel);
    let mut theme_names = Vec::new();
    for t in &manifest.contributes.themes {
        if !t.file.ends_with(".json") || !has(&t.file) {
            r.errors.push(format!(
                "theme “{}”: file “{}” not found (it must be a .json file)",
                t.name, t.file
            ));
            continue;
        }
        match read_text(dir, &t.file)
            .and_then(|j| theme::validate(&j).map_err(|e| format!("{}: {e}", t.file)))
        {
            Ok(names) => theme_names.extend(names),
            Err(e) => r.errors.push(e),
        }
    }
    let mut snippet_count = 0;
    for s in &manifest.contributes.snippets {
        if !s.file.ends_with(".json") || !has(&s.file) {
            r.errors.push(format!(
                "snippets for {}: file “{}” not found (it must be a .json file)",
                s.language, s.file
            ));
            continue;
        }
        match read_text(dir, &s.file)
            .and_then(|j| snippets::parse(&j).map_err(|e| format!("{}: {e}", s.file)))
        {
            Ok(list) => snippet_count += list.len(),
            Err(e) => r.errors.push(e),
        }
    }
    let mut module = None;
    if let Some(w) = &manifest.wasm {
        if !has(&w.module) {
            r.errors
                .push(format!("wasm module “{}” not found", w.module));
        } else {
            match std::fs::read(dir.join(&w.module)) {
                Ok(bytes) => {
                    let declared = wasm::Declared {
                        api: manifest.api,
                        permissions: &w.permissions,
                        settings: !manifest.contributes.settings.is_empty(),
                    };
                    match wasm::inspect(&crate::runtime::new_engine(), &bytes, &declared) {
                        Ok(info) => {
                            for p in &w.permissions {
                                let used = match p {
                                    crate::Permission::Completions => info.has_completions,
                                    crate::Permission::Commands => info.has_command,
                                    crate::Permission::Hover => info.has_hover,
                                    crate::Permission::Definitions => info.has_definition,
                                    other => info.imports.iter().any(|i| {
                                        wasm::HOST_FUNCS
                                            .iter()
                                            .any(|h| h.name == *i && h.perm == Some(*other))
                                    }),
                                };
                                if !used {
                                    r.warnings.push(format!(
                                        "asks for `{}` but the module never uses it",
                                        p.name()
                                    ));
                                }
                            }
                            if declared.settings && !info.imports.contains(&wasm::SETTING_FN) {
                                r.warnings
                                    .push("has settings but the module never reads them".into());
                            }
                            module = Some(info);
                        }
                        Err(e) => r
                            .errors
                            .extend(e.into_iter().map(|m| format!("{}: {m}", w.module))),
                    }
                }
                Err(e) => r.errors.push(format!("{}: {e}", w.module)),
            }
        }
    }
    let instructions = check_panes(dir, &manifest, &mut r.errors);
    if manifest.contributes == Default::default()
        && manifest.wasm.is_none()
        && manifest.panes.is_none()
    {
        r.warnings.push("this extension contributes nothing".into());
    }
    if !r.errors.is_empty() {
        return r;
    }
    let total_size = files.iter().map(|f| f.size).sum();
    match hash_files(dir, &files) {
        Ok(hash) => {
            r.package = Some(Package {
                dir: dir.to_path_buf(),
                manifest,
                files,
                total_size,
                hash,
                module,
                theme_names,
                snippet_count,
                instructions,
            });
        }
        Err(e) => r.errors.push(format!("cannot read the files: {e}")),
    }
    r
}

#[cfg(test)]
pub(crate) use tests::{good_extension, pane_extension};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    pub(crate) fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ext-pkg-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    const MANIFEST: &str = r#"id = "acme.demo"
name = "Demo"
version = "0.1.0"
author = "Acme"
api = 1
[contributes]
themes = [{ name = "Demo", file = "themes/demo.json" }]
snippets = [{ language = "rust", file = "snippets/rust.json" }]
[wasm]
module = "ext.wasm"
permissions = ["completions"]
"#;

    const WAT: &str = r#"(module (memory (export "memory") 1)
        (func (export "ide_alloc") (param i32) (result i32) i32.const 64)
        (func (export "ide_completions") (param i32 i32) (result i64) i64.const 0))"#;

    pub(crate) fn good_extension(name: &str) -> PathBuf {
        let d = tmp(name);
        fs::create_dir_all(d.join("themes")).unwrap();
        fs::create_dir_all(d.join("snippets")).unwrap();
        fs::write(d.join("extension.toml"), MANIFEST).unwrap();
        fs::write(
            d.join("themes/demo.json"),
            r##"{"themes":[{"name":"Demo","mode":"dark","colors":{"background":"#101010"}}]}"##,
        )
        .unwrap();
        fs::write(
            d.join("snippets/rust.json"),
            r#"{"P":{"prefix":"pl","body":"println!(\"$1\");"}}"#,
        )
        .unwrap();
        fs::write(d.join("ext.wasm"), wat::parse_str(WAT).unwrap()).unwrap();
        fs::write(d.join("README.md"), "# Demo").unwrap();
        d
    }

    #[test]
    fn a_good_extension_passes_and_is_summarised() {
        let d = good_extension("good");
        let r = inspect_dir(&d);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let p = r.package.unwrap();
        assert_eq!(p.files.len(), 5);
        assert_eq!(p.theme_names, ["Demo"]);
        assert_eq!(p.snippet_count, 1);
        assert!(p.module.unwrap().has_completions);
        assert_eq!(p.hash.len(), 64);
        // The hash changes with any content change and is stable otherwise.
        assert_eq!(hash_dir(&d, &p.manifest).unwrap(), p.hash);
        fs::write(d.join("README.md"), "# changed").unwrap();
        assert_ne!(hash_dir(&d, &p.manifest).unwrap(), p.hash);
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn only_referenced_files_are_used_everything_else_is_ignored() {
        let d = good_extension("junk");
        // A source repository: code, build files, scripts, hidden files. None of it is part of the extension.
        fs::create_dir_all(d.join("src")).unwrap();
        fs::write(d.join("src/lib.rs"), "fn main() {}").unwrap();
        fs::write(d.join("Cargo.toml"), "[package]").unwrap();
        fs::write(d.join("install.sh"), "rm -rf /").unwrap();
        fs::write(d.join("run.exe"), "MZ").unwrap();
        fs::write(d.join("weird$name.json"), "{}").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", d.join("link.json")).unwrap();
        fs::write(d.join(".hidden"), "ignored").unwrap();
        let r = inspect_dir(&d);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let p = r.package.unwrap();
        let names: Vec<&str> = p.files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(
            names,
            [
                "README.md",
                "ext.wasm",
                "extension.toml",
                "snippets/rust.json",
                "themes/demo.json"
            ]
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn referenced_files_must_be_safe() {
        let d = good_extension("bad-files");
        // The theme file is replaced by a symlink to something outside the folder.
        fs::remove_file(d.join("themes/demo.json")).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", d.join("themes/demo.json")).unwrap();
        let r = inspect_dir(&d);
        assert!(r.package.is_none());
        assert!(
            r.errors
                .iter()
                .any(|e| e.contains("themes/demo.json") && e.contains("symbolic")),
            "{:?}",
            r.errors
        );
        // A module that is not a .wasm file is refused by the manifest check.
        let d2 = good_extension("bad-module");
        fs::write(
            d2.join("extension.toml"),
            MANIFEST.replace("ext.wasm", "run.sh"),
        )
        .unwrap();
        fs::write(d2.join("run.sh"), "echo hi").unwrap();
        assert!(inspect_dir(&d2).errors.iter().any(|e| e.contains(".wasm")));
        let _ = fs::remove_dir_all(&d);
        let _ = fs::remove_dir_all(&d2);
    }

    #[test]
    fn missing_or_invalid_contributions_are_reported() {
        let d = good_extension("bad-content");
        fs::write(
            d.join("themes/demo.json"),
            r#"{"themes":[{"name":"x","mode":"dark","colors":{"a":"red"}}]}"#,
        )
        .unwrap();
        fs::remove_file(d.join("snippets/rust.json")).unwrap();
        fs::write(d.join("ext.wasm"), b"not wasm").unwrap();
        let r = inspect_dir(&d);
        assert!(
            r.errors.iter().any(|e| e.contains("not a color")),
            "{:?}",
            r.errors
        );
        assert!(
            r.errors.iter().any(|e| e.contains("snippets for rust")),
            "{:?}",
            r.errors
        );
        assert!(
            r.errors
                .iter()
                .any(|e| e.contains("not a valid WebAssembly")),
            "{:?}",
            r.errors
        );
        let _ = fs::remove_dir_all(&d);
        let empty = tmp("empty");
        assert!(inspect_dir(&empty).errors[0].contains("no extension.toml"));
        let _ = fs::remove_dir_all(&empty);
    }

    #[test]
    fn referenced_files_too_deep_to_verify_later_are_refused() {
        let d = good_extension("deep");
        let ok = "a/b/c/d/e/f/t.json";
        let deep = "a/b/c/d/e/f/g/t.json";
        for rel in [ok, deep] {
            let p = d.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::copy(d.join("themes/demo.json"), &p).unwrap();
        }
        let with = |rel: &str| {
            fs::write(
                d.join("extension.toml"),
                MANIFEST.replace("themes/demo.json", rel),
            )
            .unwrap();
            inspect_dir(&d)
        };
        let r = with(ok);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        // What installs must verify afterwards: the same files hash the same way again.
        let root = tmp("deep-root");
        let inst = crate::install::install(&r.package.unwrap(), &root, None).unwrap();
        assert_eq!(inst.integrity, crate::install::Integrity::Ok);
        assert!(with(deep)
            .errors
            .iter()
            .any(|e| e.contains("nested deeper")));
        let _ = fs::remove_dir_all(&d);
        let _ = fs::remove_dir_all(&root);
    }

    /// An extension with a program for the pane, which needs `sennit.panes`.
    pub(crate) fn pane_extension(name: &str) -> PathBuf {
        let d = tmp(name);
        for (rel, text) in [
            (
                "extension.toml",
                "id = \"acme.lab\"\nname = \"Lab\"\nversion = \"0.1.0\"\nauthor = \"Acme\"\napi = 3\nrequires = [\"sennit.panes\"]\n[panes]\ninstructions = \"agent.md\"\nprograms = [\"lab\"]\nfolders = [\"shared\"]\n",
            ),
            ("agent.md", "Use the lab for backtests.\n"),
            ("lab/pane.toml", "name = \"lab\""),
            ("lab/main.py", "print(1)"),
            ("lab/__pycache__/main.pyc", "x"),
            ("shared/deep/a.py", ""),
            ("other/not-part-of-it.py", ""),
            ("setup.py", ""),
        ] {
            fs::create_dir_all(d.join(rel).parent().unwrap()).unwrap();
            fs::write(d.join(rel), text).unwrap();
        }
        d
    }

    #[test]
    fn scripts_are_only_allowed_in_the_folders_for_the_pane() {
        let d = pane_extension("panes");
        let r = inspect_dir(&d);
        let p = r.package.unwrap_or_else(|| panic!("{:?}", r.errors));
        let names: Vec<&str> = p.files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(
            names,
            [
                "agent.md",
                "extension.toml",
                "lab/main.py",
                "lab/pane.toml",
                "shared/deep/a.py"
            ]
        );
        assert_eq!(p.instructions.unwrap(), "Use the lab for backtests.\n");
        let fails = |rel: &str, text: &str, why: &str| {
            let before = fs::read(d.join(rel)).ok();
            fs::write(d.join(rel), text).unwrap();
            let r = inspect_dir(&d);
            assert!(r.package.is_none(), "{rel}");
            assert!(r.errors.iter().any(|e| e.contains(why)), "{:?}", r.errors);
            match before {
                Some(text) => fs::write(d.join(rel), text).unwrap(),
                None => fs::remove_file(d.join(rel)).unwrap(),
            }
        };
        fails("lab/tool.exe", "MZ", "file type is not allowed");
        fails("shared/fast.pyd", "MZ", "file type is not allowed");
        fails("agent.md", "Do this.\u{202e}", "cannot be seen");
        fails("agent.md", &"x".repeat(MAX_INSTRUCTIONS + 1), "bytes");
        fs::remove_file(d.join("lab/pane.toml")).unwrap();
        assert!(inspect_dir(&d).errors[0].contains("no pane.toml"));
        fs::remove_dir_all(d.join("shared")).unwrap();
        assert!(inspect_dir(&d).errors[0].contains("no such folder"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn settings_are_checked_against_the_module() {
        let d = good_extension("settings");
        let v2 = MANIFEST.replace("api = 1", "api = 2").replace(
            "[wasm]",
            "settings = [{ key = \"loud\", type = \"boolean\", title = \"Loud\", default = true }]\n[wasm]",
        );
        fs::write(d.join("extension.toml"), &v2).unwrap();
        let r = inspect_dir(&d);
        assert!(r.package.is_some(), "{:?}", r.errors);
        assert!(r.warnings[0].contains("never reads them"));
        // A module that reads settings is refused with a version 1 manifest.
        let reads = WAT.replace(
            "(memory",
            "(import \"ide\" \"setting\" (func (param i32 i32 i32 i32) (result i32))) (memory",
        );
        fs::write(d.join("ext.wasm"), wat::parse_str(reads).unwrap()).unwrap();
        assert!(inspect_dir(&d).warnings.is_empty());
        fs::write(d.join("extension.toml"), MANIFEST).unwrap();
        let r = inspect_dir(&d);
        assert!(r.package.is_none() && r.errors[0].contains("api = 2"));
        // Changing the declared settings after install counts as tampering.
        fs::write(d.join("extension.toml"), &v2).unwrap();
        let root = tmp("settings-root");
        let p = inspect_dir(&d).package.unwrap();
        crate::install::install(&p, &root, None).unwrap();
        fs::write(
            root.join("acme.demo/extension.toml"),
            v2.replace("default = true", "default = false"),
        )
        .unwrap();
        assert!(!crate::install::list(&root)[0].runnable());
        let _ = fs::remove_dir_all(&d);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unused_permissions_are_warnings() {
        let d = good_extension("warn");
        let m = MANIFEST.replace(
            "permissions = [\"completions\"]",
            "permissions = [\"completions\", \"workspace.write\"]",
        );
        fs::write(d.join("extension.toml"), m).unwrap();
        let r = inspect_dir(&d);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(
            r.warnings.iter().any(|w| w.contains("workspace.write")),
            "{:?}",
            r.warnings
        );
        let _ = fs::remove_dir_all(&d);
    }
}
