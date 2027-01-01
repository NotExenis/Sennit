//! Filesystem helpers for the editor: directory listing, safe load/save, search.
use crate::matcher::Matcher;
use std::io;
use std::path::{Path, PathBuf};

/// Directory names hidden from the file tree.
const DEFAULT_HIDDEN: &[&str] = &[".git", "target", "node_modules", "__pycache__", ".venv"];

/// What the file tree, project search and project detection leave out, and how they sort.
/// Changed at runtime from the settings page.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeFilter {
    /// Folder names that are never shown or searched.
    pub hidden: Vec<String>,
    /// Show entries whose name starts with a dot.
    pub show_dotfiles: bool,
    pub folders_first: bool,
}

impl Default for TreeFilter {
    fn default() -> Self {
        Self {
            hidden: DEFAULT_HIDDEN.iter().map(|s| s.to_string()).collect(),
            show_dotfiles: true,
            folders_first: true,
        }
    }
}

static FILTER: std::sync::RwLock<Option<TreeFilter>> = std::sync::RwLock::new(None);
static MAX_FILE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(5 * 1024 * 1024);
static SEARCH_FILE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1024 * 1024);

static SEARCH_GITIGNORE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Whether project search leaves out what `.gitignore` files list.
pub fn set_search_gitignore(on: bool) {
    SEARCH_GITIGNORE.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn set_filter(f: TreeFilter) {
    if let Ok(mut g) = FILTER.write() {
        *g = Some(f);
    }
}

/// The current filter (the defaults until the settings are applied).
pub fn filter() -> TreeFilter {
    FILTER
        .read()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

/// Sets the largest file the editor opens and the largest one project search reads (bytes).
pub fn set_file_limits(max_open: u64, max_search: u64) {
    MAX_FILE.store(max_open, std::sync::atomic::Ordering::Relaxed);
    SEARCH_FILE.store(max_search, std::sync::atomic::Ordering::Relaxed);
}

pub fn max_file_bytes() -> u64 {
    MAX_FILE.load(std::sync::atomic::Ordering::Relaxed)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

/// Hides ignored folders and sorts: folders first, then files, each case-insensitively.
pub fn finish_entries(entries: Vec<Entry>) -> Vec<Entry> {
    finish_entries_with(&filter(), entries)
}

/// `finish_entries` with an explicit filter.
pub fn finish_entries_with(f: &TreeFilter, mut entries: Vec<Entry>) -> Vec<Entry> {
    entries.retain(|e| {
        !(e.is_dir && f.hidden.contains(&e.name)) && (f.show_dotfiles || !e.name.starts_with('.'))
    });
    entries.sort_by(|a, b| {
        let by_name = a.name.to_lowercase().cmp(&b.name.to_lowercase());
        if f.folders_first {
            b.is_dir.cmp(&a.is_dir).then(by_name)
        } else {
            by_name
        }
    });
    entries
}

/// Lists a directory (see `finish_entries` for the order).
pub fn read_dir(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        // `metadata` follows symlinks, so a link to a folder shows as a folder.
        let is_dir = e.metadata().map(|m| m.is_dir()).unwrap_or(false);
        out.push(Entry {
            path: e.path(),
            name,
            is_dir,
        });
    }
    Ok(finish_entries(out))
}

/// File names under `root` (a few levels deep, bounded) for guessing a project's languages.
pub fn collect_file_names(root: &Path, max_files: usize) -> Vec<String> {
    let hidden = filter().hidden;
    let mut names = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            if ft.is_dir() {
                if depth < 4 && !hidden.contains(&name) {
                    stack.push((e.path(), depth + 1));
                }
            } else {
                names.push(name);
                if names.len() >= max_files {
                    return names;
                }
            }
        }
    }
    names
}

/// Files under `root` for quick open (folders the tree hides are skipped), sorted, at most
/// `max`. The second value says the list was cut short.
pub fn list_files(root: &Path, max: usize) -> (Vec<PathBuf>, bool) {
    let f = filter();
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') && !f.show_dotfiles {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !f.hidden.contains(&name) {
                    stack.push(e.path());
                }
            } else {
                files.push(e.path());
                if files.len() >= max {
                    files.sort();
                    return (files, true);
                }
            }
        }
    }
    files.sort();
    (files, false)
}

/// The text as it should be written: optionally without trailing spaces and tabs on each
/// line, and ending in exactly one newline (the file's own style, `\n` or `\r\n`).
pub fn prepare_for_save(text: &str, trim_trailing: bool, final_newline: bool) -> String {
    let crlf = text.contains("\r\n");
    let mut out: String = if trim_trailing {
        text.split_inclusive('\n')
            .map(|line| {
                let (body, eol) = match line.strip_suffix("\r\n") {
                    Some(b) => (b, "\r\n"),
                    None => match line.strip_suffix('\n') {
                        Some(b) => (b, "\n"),
                        None => (line, ""),
                    },
                };
                format!("{}{eol}", body.trim_end_matches([' ', '\t']))
            })
            .collect()
    } else {
        text.to_string()
    };
    if final_newline && !out.is_empty() {
        let eol = if crlf { "\r\n" } else { "\n" };
        while out.ends_with("\n\n") || out.ends_with("\r\n\r\n") {
            out.truncate(out.len() - if out.ends_with("\r\n\r\n") { 2 } else { 1 });
        }
        if !out.ends_with('\n') {
            out.push_str(eol);
        }
    }
    out
}

/// Reads a text file, refusing huge or non-UTF-8 files.
pub async fn load_file(path: &Path) -> Result<String, String> {
    let bytes = load_bytes(path).await?;
    String::from_utf8(bytes).map_err(|_| "Not a UTF-8 text file.".to_string())
}

/// Reads a file for a tab, refusing ones over the size limit.
pub async fn load_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let meta = tokio::fs::metadata(path).await.map_err(|e| e.to_string())?;
    if meta.len() > max_file_bytes() {
        return Err(format!(
            "File is too large to open ({} MB limit).",
            max_file_bytes() / 1024 / 1024
        ));
    }
    tokio::fs::read(path).await.map_err(|e| e.to_string())
}

/// Writes atomically: temp file in the same folder, then rename over the target.
/// Symlinks are resolved first so the link itself is not replaced.
pub async fn save_file(path: &Path, text: &str) -> io::Result<()> {
    save_bytes(path, text.as_bytes()).await
}

/// `save_file` for contents that are already encoded.
pub async fn save_bytes(path: &Path, text: &[u8]) -> io::Result<()> {
    let target = match tokio::fs::canonicalize(path).await {
        Ok(p) => p,
        Err(_) => path.to_path_buf(),
    };
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.sennit-tmp"));
    if let Err(e) = tokio::fs::write(&tmp, text).await {
        // A half-written temp file (a full disk) must not be left next to the file.
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    if let Ok(meta) = tokio::fs::metadata(&target).await {
        let _ = tokio::fs::set_permissions(&tmp, meta.permissions()).await;
    }
    if let Err(e) = tokio::fs::rename(&tmp, &target).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    Ok(())
}

/// Writes a file that is not there yet; fails with `AlreadyExists` rather than overwrite.
pub async fn create_with(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut open = tokio::fs::OpenOptions::new();
    let mut f = open.write(true).create_new(true).open(path).await?;
    let res = async {
        f.write_all(bytes).await?;
        f.flush().await
    }
    .await;
    if res.is_err() {
        drop(f);
        let _ = tokio::fs::remove_file(path).await;
    }
    res
}

/// Most entries a single copy may touch (a guard against copying a huge tree by accident).
const COPY_MAX_ENTRIES: usize = 20_000;

/// Copies a file or folder (recursively). Symlinks are copied as symlinks, never followed.
/// Fails if the destination exists or the tree is larger than `COPY_MAX_ENTRIES`.
pub fn copy_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    if dst.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the destination exists",
        ));
    }
    let mut budget = COPY_MAX_ENTRIES;
    copy_into(src, dst, &mut budget, 0)
}

fn copy_into(src: &Path, dst: &Path, budget: &mut usize, depth: usize) -> io::Result<()> {
    if *budget == 0 || depth > 64 {
        return Err(io::Error::other("the folder is too large to copy here"));
    }
    *budget -= 1;
    let meta = std::fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        make_symlink(&std::fs::read_link(src)?, dst, src.is_dir())
    } else if meta.is_dir() {
        std::fs::create_dir(dst)?;
        for e in std::fs::read_dir(src)? {
            let e = e?;
            copy_into(&e.path(), &dst.join(e.file_name()), budget, depth + 1)?;
        }
        std::fs::set_permissions(dst, meta.permissions())
    } else {
        std::fs::copy(src, dst).map(|_| ())
    }
}

#[cfg(unix)]
fn make_symlink(target: &Path, link: &Path, _is_dir: bool) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn make_symlink(target: &Path, link: &Path, is_dir: bool) -> io::Result<()> {
    if is_dir {
        std::os::windows::fs::symlink_dir(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    }
}

/// One line that matched a project-wide search. `line` is 0-based.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub path: PathBuf,
    pub line: usize,
    /// The line trimmed, for the results list.
    pub text: String,
    /// The lines around it as they are in the file (for the hover preview): up to
    /// `CONTEXT_LINES` before, the matching line itself, then up to `CONTEXT_LINES` after.
    /// Remote search gives only the matching line.
    pub context: Vec<String>,
    /// 0-based line number of `context[0]`.
    pub context_start: usize,
}

/// Lines of context kept on each side of a search hit.
pub const CONTEXT_LINES: usize = 2;

/// The lines `line - CONTEXT_LINES ..= line + CONTEXT_LINES` (clamped), each cut to 160
/// characters, tabs shown as four spaces.
fn context_around(lines: &[&str], line: usize) -> Vec<String> {
    let start = line.saturating_sub(CONTEXT_LINES);
    let end = (line + CONTEXT_LINES + 1).min(lines.len());
    lines[start..end]
        .iter()
        .map(|l| l.replace('\t', "    ").chars().take(160).collect())
        .collect()
}

/// A planned change to one file from "replace in files".
#[derive(Debug, Clone, PartialEq)]
pub struct ReplacePlan {
    pub path: PathBuf,
    pub original: String,
    pub updated: String,
    pub count: usize,
}

/// The text files project search looks at under `root`, by name: not the folders the tree
/// hides, nor (unless switched off) what `.gitignore` files leave out. Symlinks are not
/// followed.
fn searchable_files(root: &Path) -> impl Iterator<Item = PathBuf> {
    let hidden = filter().hidden;
    let git = SEARCH_GITIGNORE.load(std::sync::atomic::Ordering::Relaxed);
    ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .parents(git)
        .git_ignore(git)
        .git_exclude(git)
        .git_global(git)
        // Also in folders that are not a git repository.
        .require_git(false)
        .filter_entry(move |e| {
            let is_dir = e.file_type().is_some_and(|t| t.is_dir());
            e.depth() == 0
                || !is_dir
                || !e
                    .file_name()
                    .to_str()
                    .is_some_and(|n| hidden.iter().any(|h| h == n))
        })
        .sort_by_file_name(|a, b| a.cmp(b))
        .build()
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(|e| e.into_path())
}

/// The file's text, unless it is too large for search, binary or not UTF-8.
fn read_searchable(path: &Path) -> Option<String> {
    let limit = SEARCH_FILE.load(std::sync::atomic::Ordering::Relaxed);
    if std::fs::metadata(path).ok()?.len() > limit {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().take(8000).any(|b| *b == 0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// What "replace in files" would change under `root`: the text files (same rules as the
/// search) with a match, with their new content. Nothing is written.
pub fn plan_replace(root: &Path, find: &Matcher, replacement: &str) -> Vec<ReplacePlan> {
    let mut plans = Vec::new();
    for path in searchable_files(root) {
        let Some(original) = read_searchable(&path) else {
            continue;
        };
        if let Some((updated, count)) = find.replace(&original, replacement) {
            plans.push(ReplacePlan {
                path,
                original,
                updated,
                count,
            });
        }
    }
    plans.sort_by(|a, b| a.path.cmp(&b.path));
    plans
}

/// Byte ranges in `text` that match `query` ignoring case, left to right, not overlapping.
/// Works on whole characters, so ranges always fall on character boundaries.
pub fn match_ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let mut out = Vec::new();
    if needle.is_empty() {
        return out;
    }
    let mut i = 0;
    while i < text.len() {
        let (mut k, mut end) = (0, i);
        'chars: for (off, c) in text[i..].char_indices() {
            for lc in c.to_lowercase() {
                if needle.get(k) != Some(&lc) {
                    break 'chars;
                }
                k += 1;
            }
            end = i + off + c.len_utf8();
            if k == needle.len() {
                break;
            }
        }
        if k == needle.len() {
            out.push(i..end);
            i = end;
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

/// The lines that match `find` in the text files under `root`, in path then line order, and
/// whether the `max_hits` limit cut the list short. Gives up (returning what it has) as soon
/// as `stop()` is true; checked before every file, so a search made stale by more typing does
/// not keep the disk busy.
pub fn search_files(
    root: &Path,
    find: &Matcher,
    max_hits: usize,
    stop: &dyn Fn() -> bool,
) -> (Vec<SearchHit>, bool) {
    let mut hits = Vec::new();
    for path in searchable_files(root) {
        if stop() {
            return (hits, false);
        }
        let Some(text) = read_searchable(&path) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        for (line, l) in lines.iter().enumerate() {
            if find.is_match(l) {
                if hits.len() >= max_hits {
                    return (hits, true);
                }
                hits.push(SearchHit {
                    path: path.clone(),
                    line,
                    text: l.trim().chars().take(200).collect(),
                    context: context_around(&lines, line),
                    context_start: line.saturating_sub(CONTEXT_LINES),
                });
            }
        }
    }
    (hits, false)
}

/// Highlighter language for a file, chosen by extension (`text` when unknown).
pub fn language_name(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => "rust",
        "py" | "pyi" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "go" => "go",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "java" => "java",
        "cs" => "csharp",
        "php" | "phtml" => "php",
        "rt" => "rattle",
        "antt" => "antt",
        "blood" => "blood",
        "sh" | "bash" | "zsh" => "bash",
        "html" | "htm" => "html",
        "css" | "scss" => "css",
        "toml" => "toml",
        "yml" | "yaml" => "yaml",
        "md" | "markdown" => "markdown",
        "sql" => "sql",
        "json" | "jsonc" => "json",
        _ => "text",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn context_is_clamped_and_tidied() {
        let lines = ["a", "b", "\tc", "d", "e", "f"];
        assert_eq!(context_around(&lines, 2), ["a", "b", "    c", "d", "e"]);
        assert_eq!(context_around(&lines, 0), ["a", "b", "    c"]);
        assert_eq!(context_around(&lines, 5), ["d", "e", "f"]);
        let long = "x".repeat(500);
        assert_eq!(context_around(&[long.as_str()], 0)[0].len(), 160);
    }

    #[core::prelude::v1::test]
    fn finds_matches_ignoring_case() {
        assert_eq!(match_ranges("Foo foo FOO", "foo"), [0..3, 4..7, 8..11]);
        assert_eq!(match_ranges("aaaa", "aa"), [0..2, 2..4]);
        assert!(match_ranges("abc", "").is_empty());
        assert!(match_ranges("abc", "abcd").is_empty());
        // Ranges fall on character boundaries with multi-byte text.
        let t = "Ärger ärger";
        let r = match_ranges(t, "ÄRGER");
        assert_eq!(r.len(), 2);
        assert_eq!(&t[r[1].clone()], "ärger");
        assert_eq!(match_ranges("x😀y😀", "😀"), [1..5, 6..10]);
    }

    fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sennit-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn plain(q: &str) -> Matcher {
        Matcher::new(q, Default::default()).unwrap()
    }

    #[test]
    fn plans_a_replace_without_writing() {
        let d = tempdir("replace");
        std::fs::create_dir_all(d.join("node_modules")).unwrap();
        std::fs::write(d.join("a.txt"), "hello Hello").unwrap();
        std::fs::write(d.join("b.txt"), "unrelated").unwrap();
        std::fs::write(d.join("node_modules/c.txt"), "hello").unwrap();
        std::fs::write(d.join("bin.dat"), b"hello\0\0").unwrap();
        let plans = plan_replace(&d, &plain("hello"), "bye");
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].path, d.join("a.txt"));
        assert_eq!((plans[0].updated.as_str(), plans[0].count), ("bye bye", 2));
        assert_eq!(
            std::fs::read_to_string(d.join("a.txt")).unwrap(),
            "hello Hello"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn lists_files_for_quick_open() {
        let d = tempdir("listfiles");
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("node_modules")).unwrap();
        std::fs::write(d.join("src/b.rs"), "").unwrap();
        std::fs::write(d.join("a.txt"), "").unwrap();
        std::fs::write(d.join(".hidden"), "").unwrap();
        std::fs::write(d.join("node_modules/x.js"), "").unwrap();
        let (files, cut) = list_files(&d, 100);
        assert!(!cut);
        // Dotfiles follow the tree filter (shown by default); hidden folders never appear.
        assert_eq!(
            files,
            vec![d.join(".hidden"), d.join("a.txt"), d.join("src/b.rs")]
        );
        assert!(list_files(&d, 1).1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn prepares_text_for_saving() {
        assert_eq!(prepare_for_save("a  \nb\t\n", true, false), "a\nb\n");
        assert_eq!(prepare_for_save("a \r\nb", true, true), "a\r\nb\r\n");
        assert_eq!(prepare_for_save("a\n\n\n", false, true), "a\n");
        assert_eq!(prepare_for_save("a", false, true), "a\n");
        assert_eq!(
            prepare_for_save("", true, true),
            "",
            "an empty file stays empty"
        );
        assert_eq!(
            prepare_for_save("  keep leading  ", false, false),
            "  keep leading  "
        );
        assert_eq!(prepare_for_save("x  ", true, false), "x");
    }

    #[test]
    fn filter_hides_folders_dotfiles_and_sorts() {
        let e = |name: &str, is_dir: bool| Entry {
            path: PathBuf::from(name),
            name: name.to_string(),
            is_dir,
        };
        let entries = || {
            vec![
                e("b.txt", false),
                e(".env", false),
                e("node_modules", true),
                e("src", true),
                e("A.md", false),
            ]
        };
        let names = |v: Vec<Entry>| v.into_iter().map(|e| e.name).collect::<Vec<_>>();
        let f = TreeFilter::default();
        assert_eq!(
            names(finish_entries_with(&f, entries())),
            ["src", ".env", "A.md", "b.txt"]
        );
        let f = TreeFilter {
            show_dotfiles: false,
            folders_first: false,
            ..TreeFilter::default()
        };
        assert_eq!(
            names(finish_entries_with(&f, entries())),
            ["A.md", "b.txt", "src"]
        );
        let f = TreeFilter {
            hidden: vec!["src".into()],
            ..TreeFilter::default()
        };
        assert!(names(finish_entries_with(&f, entries()))
            .iter()
            .any(|n| n == "node_modules"));
        assert!(!names(finish_entries_with(&f, entries()))
            .iter()
            .any(|n| n == "src"));
    }

    #[test]
    fn lists_folders_first_and_skips_ignored() {
        let d = tempdir("list");
        std::fs::create_dir(d.join("zeta")).unwrap();
        std::fs::create_dir(d.join("target")).unwrap();
        std::fs::create_dir(d.join(".git")).unwrap();
        std::fs::write(d.join("Beta.txt"), "").unwrap();
        std::fs::write(d.join("alpha.txt"), "").unwrap();
        let names: Vec<_> = read_dir(&d).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["zeta", "alpha.txt", "Beta.txt"]);
    }

    #[tokio::test]
    async fn save_is_atomic_and_roundtrips_crlf() {
        let d = tempdir("save");
        let f = d.join("a.txt");
        let text = "one\r\ntwo\r\n";
        save_file(&f, text).await.unwrap();
        assert_eq!(load_file(&f).await.unwrap(), text);
        assert!(!d.join(".a.txt.sennit-tmp").exists());
        save_file(&f, "new").await.unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "new");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn save_through_symlink_keeps_link() {
        let d = tempdir("link");
        let real = d.join("real.txt");
        let link = d.join("link.txt");
        std::fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        save_file(&link, "new").await.unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
    }

    #[tokio::test]
    async fn rejects_binary() {
        let d = tempdir("bin");
        let f = d.join("b.bin");
        std::fs::write(&f, [0xff, 0xfe, 0x00]).unwrap();
        assert!(load_file(&f).await.is_err());
    }

    #[test]
    fn copies_files_and_folders_recursively_without_overwriting() {
        let d = tempdir("copy");
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/f.txt"), "one").unwrap();
        std::fs::write(d.join("a/b/g.txt"), "two").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("f.txt", d.join("a/link")).unwrap();
        copy_recursive(&d.join("a"), &d.join("a2")).unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("a2/b/g.txt")).unwrap(),
            "two"
        );
        #[cfg(unix)]
        assert_eq!(
            std::fs::read_link(d.join("a2/link")).unwrap(),
            Path::new("f.txt")
        );
        assert!(
            copy_recursive(&d.join("a"), &d.join("a2")).is_err(),
            "never overwrites"
        );
        copy_recursive(&d.join("a/f.txt"), &d.join("f2.txt")).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("f2.txt")).unwrap(), "one");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn language_by_extension() {
        assert_eq!(language_name(Path::new("a/b.RS")), "rust");
        assert_eq!(language_name(Path::new("x.tsx")), "tsx");
        assert_eq!(language_name(Path::new("Makefile")), "text");
        assert_eq!(language_name(Path::new("index.php")), "php");
        assert_eq!(language_name(Path::new("views/home.phtml")), "php");
        assert_eq!(language_name(Path::new("src/lib.rt")), "rattle");
        assert_eq!(language_name(Path::new("proofs/Lib.antt")), "antt");
        assert_eq!(language_name(Path::new("package.blood")), "blood");
    }

    #[test]
    fn project_search_finds_skips_and_limits() {
        let d = tempdir("search");
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("target")).unwrap();
        std::fs::write(d.join("src/a.rs"), "fn main() {}\nlet Needle = 1;\n").unwrap();
        std::fs::write(d.join("src/b.txt"), "nothing\nanother needle here\n").unwrap();
        std::fs::write(d.join("target/c.rs"), "needle in ignored dir").unwrap();
        std::fs::write(d.join("bin.dat"), b"needle\0\0binary").unwrap();
        let go = || false;
        let (hits, truncated) = search_files(&d, &plain("NEEDLE"), 100, &go);
        assert!(!truncated);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, d.join("src/a.rs"));
        assert_eq!(
            (hits[0].line, hits[0].text.as_str()),
            (1, "let Needle = 1;")
        );
        // Context: the line before (no line 0 before it) and nothing after the last line.
        assert_eq!(hits[0].context, ["fn main() {}", "let Needle = 1;"]);
        assert_eq!(hits[0].context_start, 0);
        assert_eq!(hits[1].path, d.join("src/b.txt"));
        let (hits, truncated) = search_files(&d, &plain("needle"), 1, &go);
        assert_eq!(hits.len(), 1);
        assert!(truncated);
        // A search that is told to stop gives up straight away.
        assert!(search_files(&d, &plain("needle"), 100, &|| true)
            .0
            .is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn a_new_file_never_replaces_one() {
        let d = tempdir("create");
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("a");
        create_with(&f, b"one").await.unwrap();
        let again = create_with(&f, b"two").await.unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&f).unwrap(), b"one");
        assert!(create_with(&d.join("no/b"), b"x").await.is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn project_search_follows_gitignore() {
        let d = tempdir("gitignore");
        std::fs::create_dir_all(d.join("dist")).unwrap();
        std::fs::create_dir_all(d.join("web/out")).unwrap();
        std::fs::write(d.join(".gitignore"), "/dist\n*.log\n!keep.log\n").unwrap();
        std::fs::write(d.join("web/.gitignore"), "out/\n").unwrap();
        for f in [
            "a.txt",
            ".env",
            "x.log",
            "keep.log",
            "dist/b.js",
            "web/c.js",
            "web/out/d.js",
        ] {
            std::fs::write(d.join(f), "needle").unwrap();
        }
        let (hits, _) = search_files(&d, &plain("needle"), 100, &|| false);
        let found: Vec<_> = hits
            .iter()
            .map(|h| h.path.strip_prefix(&d).unwrap().to_path_buf())
            .collect();
        assert_eq!(
            found,
            [".env", "a.txt", "keep.log", "web/c.js"].map(PathBuf::from)
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
