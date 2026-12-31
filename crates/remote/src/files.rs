//! Remote file operations over the multiplexed `ssh` connection.
//!
//! Every operation is one POSIX `sh` script piped to `ssh <host> sh -s`, so the
//! remote login shell (bash, fish, ...) never parses our quoting. File contents
//! travel base64-encoded inside the script. Saves are atomic (temp file in the
//! same folder, then `mv`) and conflict-checked against a size+mtime stamp.
//! Needs only POSIX tools on the server (GNU or BSD `stat`/`find`).
use crate::{base_args, classify, Check, Target};
use base64::Engine;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Size and modification time of a remote file, used to detect outside changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStamp(pub String);

/// One matching line of a search. `line` is 0-based; `path` is absolute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub path: String,
    pub line: usize,
    pub text: String,
}

/// How a search matches. With `regex` the pattern is a POSIX extended one (`grep -E`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

/// Folders never searched (same as the local tree hides).
const SEARCH_SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", "__pycache__", ".venv"];

/// One directory entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub is_dir: bool,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RemoteError {
    #[error("could not run ssh: {0}")]
    Spawn(String),
    #[error("not connected ({0})")]
    NotConnected(String),
    #[error("{0}")]
    Failed(String),
    #[error("it already exists")]
    Exists,
    #[error("the file changed on the server since it was opened")]
    Conflict,
    #[error("the file is too large to edit")]
    TooLarge,
    #[error("the server has no trash for this place")]
    NoTrash,
}

pub(crate) type Result<T> = std::result::Result<T, RemoteError>;

enum Transport {
    Ssh,
    /// Runs the script in a local `sh` (tests only).
    #[cfg(all(test, unix))]
    Local {
        data_home: Option<PathBuf>,
    },
}

/// A connection to one host (shares the user's ssh multiplexing). Cheap to clone.
pub struct Session {
    target: Target,
    control_dir: PathBuf,
    transport: Transport,
    /// Extra `ssh` arguments (e.g. `-o IdentityFile=...`), placed before the host.
    extra_args: Vec<String>,
}

/// Single-quotes a string for POSIX `sh`.
pub(crate) fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Remote paths are always POSIX. On Windows a path built with `PathBuf::join` uses
/// backslashes, so they become `/` before a path goes to the server (a backslash in a
/// real remote file name is not supported from Windows). Unchanged everywhere else.
pub(crate) fn posix(p: &str) -> std::borrow::Cow<'_, str> {
    if cfg!(windows) && p.contains('\\') {
        p.replace('\\', "/").into()
    } else {
        p.into()
    }
}

/// Quotes a path for `sh` (after converting it to POSIX form).
pub(crate) fn sqp(p: &str) -> String {
    sq(&posix(p))
}

/// What the script printed. Before the mark is what the login shell prints when it starts, for
/// example from an `echo` in `.bashrc`; it must not end up in a file that is read.
fn after_mark(mut out: Vec<u8>, mark: &str) -> Option<Vec<u8>> {
    let mark = format!("{mark}\n").into_bytes();
    let at = out.windows(mark.len()).position(|w| w == mark)?;
    out.drain(..at + mark.len());
    Some(out)
}

/// A `sh` expression for a path, expanding a leading `~` to `$HOME`.
fn path_expr(path: &str) -> String {
    let path = posix(path);
    match &*path {
        "~" => "\"$HOME\"".to_string(),
        p if p.starts_with("~/") => format!("\"$HOME\"{}", sq(&p[1..])),
        p => sq(p),
    }
}

/// Helper functions shared by all scripts (GNU and BSD variants).
const PRELUDE: &str = r#"
st() { stat -c '%s %Y' -- "$1" 2>/dev/null || stat -f '%z %m' -- "$1"; }
b64d() { base64 -d 2>/dev/null || base64 -D; }
"#;

impl Session {
    pub fn new(target: Target, control_dir: PathBuf) -> Self {
        Self {
            target,
            control_dir,
            transport: Transport::Ssh,
            extra_args: Vec::new(),
        }
    }

    /// Adds extra `ssh` arguments for every connection of this session.
    pub fn with_ssh_args(mut self, args: Vec<String>) -> Self {
        self.extra_args = args;
        self
    }

    pub(crate) fn target(&self) -> &Target {
        &self.target
    }

    pub(crate) fn control_dir(&self) -> &std::path::Path {
        &self.control_dir
    }

    pub(crate) fn extra_args(&self) -> &[String] {
        &self.extra_args
    }

    #[cfg(all(test, unix))]
    pub(crate) fn is_local(&self) -> bool {
        matches!(self.transport, Transport::Local { .. })
    }

    #[cfg(all(test, unix))]
    pub(crate) fn local() -> Self {
        Self {
            target: Target::alias("localhost").unwrap(),
            control_dir: PathBuf::new(),
            transport: Transport::Local { data_home: None },
            extra_args: Vec::new(),
        }
    }

    /// Like `local`, with a trash of its own.
    #[cfg(all(test, unix))]
    pub(crate) fn local_with_data_home(dir: &std::path::Path) -> Self {
        Self {
            transport: Transport::Local {
                data_home: Some(dir.into()),
            },
            ..Self::local()
        }
    }

    /// Interactive `ssh` command for the terminal pane, in `dir` when given.
    pub fn terminal_command(&self, dir: Option<&str>) -> Vec<String> {
        match dir {
            Some(d) => crate::terminal_command_in(&self.target, &self.control_dir, d),
            None => crate::terminal_command(&self.target, &self.control_dir),
        }
    }

    /// Mounts `remote_root` with sshfs at `mount_point` (see `mount`).
    pub async fn mount(
        &self,
        remote_root: &str,
        mount_point: &std::path::Path,
    ) -> std::result::Result<(), String> {
        crate::mount(
            &self.target,
            &self.control_dir,
            &self.extra_args,
            remote_root,
            mount_point,
        )
        .await
    }

    /// Where this host's `remote_root` is (or would be) mounted under `data_dir`.
    pub fn mount_point(&self, data_dir: &std::path::Path, remote_root: &str) -> PathBuf {
        crate::mount_point(data_dir, &self.target.display(), remote_root)
    }

    /// Non-interactive connection attempt (never prompts), see `check`.
    pub async fn check(&self) -> Check {
        crate::check(&self.target, &self.control_dir).await
    }

    /// Closes the connection and waits (for use while the app is quitting).
    pub fn disconnect_blocking(&self) {
        if !crate::MULTIPLEXING {
            return;
        }
        let _ = std::process::Command::new("ssh")
            .args(["-O", "exit"])
            .args(base_args(&self.target, &self.control_dir))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    /// Whether the multiplexed connection is currently open.
    pub async fn is_connected(&self) -> bool {
        crate::is_connected(&self.target, &self.control_dir).await
    }

    /// Closes the multiplexed connection (also ends sessions running through it).
    pub async fn disconnect(&self) -> std::result::Result<(), String> {
        crate::disconnect(&self.target, &self.control_dir).await
    }

    /// `ssh -N` command for the terminal pane: log in, keep the connection, no shell.
    pub fn login_command(&self) -> Vec<String> {
        crate::login_command(&self.target, &self.control_dir)
    }

    /// Short name for the UI, e.g. `user@host`.
    pub fn label(&self) -> String {
        self.target.display()
    }

    /// Runs a script; returns stdout, or the error mapped from its exit code.
    pub(crate) async fn run(&self, script: &str) -> Result<Vec<u8>> {
        let mut cmd = match &self.transport {
            Transport::Ssh => {
                let mut c = Command::new("ssh");
                c.args(["-o", "BatchMode=yes", "-o"])
                    .arg(format!("ConnectTimeout={}", crate::connect_timeout_secs()))
                    .args(&self.extra_args)
                    .args(base_args(&self.target, &self.control_dir))
                    .args(["sh", "-s"]);
                c
            }
            #[cfg(all(test, unix))]
            Transport::Local { data_home } => {
                let mut c = Command::new("sh");
                c.arg("-s");
                if let Some(d) = data_home {
                    c.env("XDG_DATA_HOME", d);
                }
                c
            }
        };
        crate::quiet(&mut cmd);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| RemoteError::Spawn(e.to_string()))?;
        let mut stdin = child.stdin.take();
        let mark = crate::exec::mark();
        let body = format!("{PRELUDE}\nprintf '%s\\n' {mark}\n{script}\n");
        let feed = async move {
            if let Some(mut si) = stdin.take() {
                let _ = si.write_all(body.as_bytes()).await;
            }
        };
        let (out, ()) = tokio::join!(
            tokio::time::timeout(Duration::from_secs(60), child.wait_with_output()),
            feed
        );
        let out = match out {
            Err(_) => return Err(RemoteError::Failed("timed out".into())),
            Ok(Err(e)) => return Err(RemoteError::Spawn(e.to_string())),
            Ok(Ok(o)) => o,
        };
        if out.status.success() {
            return after_mark(out.stdout, &mark)
                .ok_or_else(|| RemoteError::Failed("the server gave an unexpected answer".into()));
        }
        let err = String::from_utf8_lossy(&out.stderr);
        match out.status.code() {
            Some(3) => Err(RemoteError::TooLarge),
            Some(4) => Err(RemoteError::Conflict),
            Some(7) => Err(RemoteError::Exists),
            Some(9) => Err(RemoteError::NoTrash),
            // 255 is ssh's own failure (no connection, auth needed).
            Some(255) => match classify(&err) {
                Check::NeedsTerminal(m) | Check::Unreachable(m) => {
                    Err(RemoteError::NotConnected(m))
                }
                Check::Ready => Err(RemoteError::Failed("ssh failed".into())),
            },
            _ => {
                let msg = err.trim().lines().last().unwrap_or("").trim();
                Err(RemoteError::Failed(if msg.is_empty() {
                    format!("failed (exit {:?})", out.status.code())
                } else {
                    msg.to_string()
                }))
            }
        }
    }

    /// Resolves a folder (`~` allowed) to its absolute, symlink-free path.
    pub async fn resolve_dir(&self, path: &str) -> Result<String> {
        let out = self
            .run(&format!(
                "cd -- {} 2>/dev/null || {{ echo 'no such folder' >&2; exit 2; }}\npwd -P",
                path_expr(path)
            ))
            .await?;
        Ok(String::from_utf8_lossy(&out)
            .trim_end_matches('\n')
            .to_string())
    }

    /// The login user's home folder.
    pub async fn home(&self) -> Result<String> {
        self.resolve_dir("~").await
    }

    /// Lists a folder (unsorted; symlinks to folders count as folders).
    pub async fn list_dir(&self, path: &str) -> Result<Vec<RemoteEntry>> {
        let script = format!(
            r#"cd -- {p} 2>/dev/null || {{ echo 'cannot open folder' >&2; exit 2; }}
if find -L . -mindepth 1 -maxdepth 1 -printf '' 2>/dev/null; then
  find -L . -mindepth 1 -maxdepth 1 -printf '%y %f\0'
else
  ls -1A | while IFS= read -r l; do
    if [ -d "$l" ]; then printf 'd %s\0' "$l"; else printf 'f %s\0' "$l"; fi
  done
fi"#,
            p = path_expr(path)
        );
        Ok(parse_listing(&self.run(&script).await?))
    }

    /// Case-insensitive substring search over text files under `root` (`grep -rI`).
    /// Returns at most `max_hits` hits and whether more existed.
    pub async fn search(
        &self,
        root: &str,
        query: &str,
        opts: SearchOptions,
        max_hits: usize,
    ) -> Result<(Vec<SearchHit>, bool)> {
        let excludes: String = SEARCH_SKIP_DIRS
            .iter()
            .map(|d| format!(" --exclude-dir={d}"))
            .collect();
        let flags = format!(
            "{}{}{}",
            if opts.regex { "E" } else { "F" },
            if opts.case { "" } else { "i" },
            if opts.word { "w" } else { "" }
        );
        // `--null` puts a NUL after the file name, so names containing `:` parse safely.
        let script = format!(
            "cd -- {root} 2>/dev/null || {{ echo 'cannot open folder' >&2; exit 2; }}\n\
             grep -rIn{flags} --null -s{excludes} -e {q} -- . | head -n {n}",
            root = path_expr(root),
            flags = flags,
            q = sq(query),
            n = max_hits + 1
        );
        let out = self.run(&script).await?;
        let mut hits = parse_hits(&out, root);
        let truncated = hits.len() > max_hits;
        hits.truncate(max_hits);
        hits.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
        Ok((hits, truncated))
    }

    /// Reads a text file (at most `max_bytes`) and its stamp.
    pub async fn read_file(&self, path: &str, max_bytes: u64) -> Result<(Vec<u8>, FileStamp)> {
        let script = format!(
            r#"p={p}
[ -f "$p" ] || {{ echo 'not a regular file' >&2; exit 2; }}
[ -r "$p" ] || {{ echo 'Permission denied' >&2; exit 2; }}
sz=$(wc -c < "$p" | tr -d ' ')
[ "$sz" -le {max} ] || exit 3
st "$p"
cat -- "$p""#,
            p = sqp(path),
            max = max_bytes
        );
        let out = self.run(&script).await?;
        let nl = out
            .iter()
            .position(|b| *b == b'\n')
            .ok_or_else(|| RemoteError::Failed("unexpected reply".into()))?;
        let stamp = String::from_utf8_lossy(&out[..nl]).to_string();
        Ok((out[nl + 1..].to_vec(), FileStamp(stamp)))
    }

    /// Writes atomically. With `expected`, fails with `Conflict` if the file's
    /// stamp differs (it changed on the server). Returns the new stamp.
    pub async fn write_file(
        &self,
        path: &str,
        data: &[u8],
        expected: Option<&FileStamp>,
    ) -> Result<FileStamp> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(data);
        let check = match expected {
            Some(FileStamp(s)) => format!("[ \"$(st \"$p\" 2>/dev/null)\" = {} ] || exit 4", sq(s)),
            None => String::new(),
        };
        let script = format!(
            r#"p={p}
p=$(readlink -f -- "$p" 2>/dev/null || printf %s "$p")
t="$p.sennit-tmp.$$"
{check}
if [ -e "$p" ]; then cp -p -- "$p" "$t" || exit 5; else : > "$t" || exit 5; fi
printf %s '{b64}' | b64d > "$t" || {{ rm -f -- "$t"; exit 5; }}
mv -f -- "$t" "$p" || {{ rm -f -- "$t"; exit 6; }}
st "$p""#,
            p = sqp(path)
        );
        let out = self.run(&script).await?;
        Ok(FileStamp(String::from_utf8_lossy(&out).trim().to_string()))
    }

    /// Writes a file that is not there yet, in one step; fails with `Exists` if the name is
    /// taken, also when that happened while it was written. Returns the stamp.
    pub async fn write_new_file(&self, path: &str, data: &[u8]) -> Result<FileStamp> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(data);
        // `ln` never replaces a file; where links do not work, `mv` after one more look.
        let script = format!(
            r#"p={p}
d=$(dirname -- "$p")
[ -d "$d" ] || {{ echo 'There is no such folder.' >&2; exit 2; }}
[ -d "$p" ] && {{ echo 'That is a folder. Add a file name.' >&2; exit 2; }}
taken() {{ [ -e "$p" ] || [ -L "$p" ]; }}
taken && exit 7
t="$p.sennit-tmp.$$"
: > "$t" || exit 5
printf %s '{b64}' | b64d > "$t" || {{ rm -f -- "$t"; exit 5; }}
if ln -- "$t" "$p" 2>/dev/null; then rm -f -- "$t"
elif taken; then rm -f -- "$t"; exit 7
else mv -f -- "$t" "$p" || {{ rm -f -- "$t"; exit 6; }}
fi
st "$p""#,
            p = sqp(path)
        );
        let out = self.run(&script).await?;
        Ok(FileStamp(String::from_utf8_lossy(&out).trim().to_string()))
    }

    /// Creates an empty file; fails with `Exists` if the name is taken.
    pub async fn create_file(&self, path: &str) -> Result<()> {
        self.run(&format!(
            "p={}\n[ -e \"$p\" ] && exit 7\n: > \"$p\"",
            sqp(path)
        ))
        .await
        .map(|_| ())
    }

    /// Creates a folder and those above it, as far as they are missing.
    pub async fn create_dirs(&self, path: &str) -> Result<()> {
        self.run(&format!("mkdir -p -- {}", sqp(path)))
            .await
            .map(|_| ())
    }

    /// Like `create_dirs`, but what is new is for the user alone.
    pub async fn create_private_dirs(&self, path: &str) -> Result<()> {
        self.run(&format!("umask 077; mkdir -p -- {}", sqp(path)))
            .await
            .map(|_| ())
    }

    /// Creates a folder; fails with `Exists` if the name is taken.
    pub async fn create_dir(&self, path: &str) -> Result<()> {
        self.run(&format!(
            "p={}\n[ -e \"$p\" ] && exit 7\nmkdir -- \"$p\"",
            sqp(path)
        ))
        .await
        .map(|_| ())
    }

    /// Copies a file or folder (`cp -Rp`); fails with `Exists` rather than overwrite.
    pub async fn copy(&self, from: &str, to: &str) -> Result<()> {
        self.run(&format!(
            "f={}\nt={}\n[ -e \"$t\" ] && exit 7\ncp -Rp -- \"$f\" \"$t\"",
            sqp(from),
            sqp(to)
        ))
        .await
        .map(|_| ())
    }

    /// Renames or moves; fails with `Exists` rather than overwrite.
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.run(&format!(
            "f={}\nt={}\n[ -e \"$t\" ] && exit 7\nmv -- \"$f\" \"$t\"",
            sqp(from),
            sqp(to)
        ))
        .await
        .map(|_| ())
    }

    /// Permanently deletes a file or folder. See `trash` for the way back.
    pub async fn delete(&self, path: &str) -> Result<()> {
        self.run(&format!(
            "p={}\ncase \"$p\" in /|'') echo 'refusing' >&2; exit 8;; esac\nrm -rf -- \"$p\"",
            sqp(path)
        ))
        .await
        .map(|_| ())
    }
}

/// Parses `grep --null -n` output: `<file>\0<line>:<text>\n` per match.
fn parse_hits(out: &[u8], root: &str) -> Vec<SearchHit> {
    out.split(|b| *b == b'\n')
        .filter_map(|l| {
            let nul = l.iter().position(|b| *b == 0)?;
            let rel = String::from_utf8_lossy(&l[..nul]);
            let rest = &l[nul + 1..];
            let colon = rest.iter().position(|b| *b == b':')?;
            let line: usize = std::str::from_utf8(&rest[..colon]).ok()?.parse().ok()?;
            let text: String = String::from_utf8_lossy(&rest[colon + 1..])
                .trim()
                .chars()
                .take(200)
                .collect();
            let rel = rel.strip_prefix("./").unwrap_or(&rel);
            Some(SearchHit {
                path: format!("{}/{rel}", root.trim_end_matches('/')),
                line: line.saturating_sub(1),
                text,
            })
        })
        .collect()
}

/// Parses the NUL-separated `<type> <name>` records of a listing.
fn parse_listing(out: &[u8]) -> Vec<RemoteEntry> {
    out.split(|b| *b == 0)
        .filter(|r| r.len() > 2 && r[1] == b' ')
        .map(|r| RemoteEntry {
            is_dir: r[0] == b'd',
            name: String::from_utf8_lossy(&r[2..]).into_owned(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("sennit-remote-fs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // macOS temp folders are symlinks (/var -> /private/var): compare real paths.
        d.canonicalize().unwrap()
    }

    #[test]
    fn what_the_login_shell_prints_is_no_part_of_the_answer() {
        let cut = |out: &str| after_mark(out.into(), "m1");
        assert_eq!(
            cut("Welcome!\nm1\n14 99\ntext\n").unwrap(),
            b"14 99\ntext\n"
        );
        assert_eq!(cut("m1\n").unwrap(), b"");
        assert_eq!(cut("Welcome!\n"), None);
    }

    #[test]
    fn paths_become_posix_only_on_windows() {
        let converted = posix("/home/u\\sub\\f.txt");
        if cfg!(windows) {
            assert_eq!(converted, "/home/u/sub/f.txt");
        } else {
            assert_eq!(
                converted, "/home/u\\sub\\f.txt",
                "a backslash is a legal file name character on Unix"
            );
        }
        assert_eq!(posix("/plain/path"), "/plain/path");
    }

    #[test]
    fn quotes_awkward_paths() {
        assert_eq!(sq("a b"), "'a b'");
        assert_eq!(sq("it's"), "'it'\\''s'");
        assert_eq!(path_expr("~"), "\"$HOME\"");
        assert_eq!(path_expr("~/my dir"), "\"$HOME\"'/my dir'");
        assert_eq!(path_expr("/x"), "'/x'");
    }

    #[test]
    fn parses_listing_records() {
        let l = parse_listing(b"d src\0f a b.txt\0f line\nbreak\0x\0");
        assert_eq!(l.len(), 3);
        assert!(l[0].is_dir);
        assert_eq!(l[1].name, "a b.txt");
        assert_eq!(l[2].name, "line\nbreak");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_new_file_never_replaces_one() {
        let d = tmp("new");
        let s = Session::local();
        let at = |n: &str| d.join(n).to_string_lossy().into_owned();
        let stamp = s.write_new_file(&at("it's new"), b"a\0b").await.unwrap();
        let (data, read) = s.read_file(&at("it's new"), 100).await.unwrap();
        assert_eq!((data.as_slice(), &read), (&b"a\0b"[..], &stamp));
        assert_eq!(
            s.write_new_file(&at("it's new"), b"other").await,
            Err(RemoteError::Exists)
        );
        std::os::unix::fs::symlink(d.join("nowhere"), d.join("link")).unwrap();
        assert_eq!(
            s.write_new_file(&at("link"), b"x").await,
            Err(RemoteError::Exists)
        );
        std::fs::create_dir(d.join("dir")).unwrap();
        for (to, why) in [
            ("dir", "That is a folder. Add a file name."),
            ("no/f", "There is no such folder."),
        ] {
            assert_eq!(
                s.write_new_file(&at(to), b"x").await,
                Err(RemoteError::Failed(why.into()))
            );
        }
        assert_eq!(std::fs::read(d.join("it's new")).unwrap(), b"a\0b");
        // No temporary files are left.
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn lists_reads_writes_and_detects_conflicts() {
        let d = tmp("rw");
        let s = Session::local();
        let dir = d.to_string_lossy().into_owned();
        std::fs::create_dir(d.join("sub dir")).unwrap();
        std::fs::write(d.join("it's.txt"), "hello\n").unwrap();
        std::os::unix::fs::symlink(d.join("sub dir"), d.join("link")).unwrap();

        let mut l = s.list_dir(&dir).await.unwrap();
        l.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<_> = l.iter().map(|e| (e.name.as_str(), e.is_dir)).collect();
        assert_eq!(
            names,
            [("it's.txt", false), ("link", true), ("sub dir", true)]
        );

        let file = format!("{dir}/it's.txt");
        let (data, stamp) = s.read_file(&file, 1000).await.unwrap();
        assert_eq!(data, b"hello\n");

        let new = s
            .write_file(&file, "héllo\nworld".as_bytes(), Some(&stamp))
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("it's.txt")).unwrap(),
            "héllo\nworld"
        );
        assert_ne!(new.0, "");

        // Someone else changes the file: our stale stamp must be refused.
        std::fs::write(d.join("it's.txt"), "other change, longer").unwrap();
        assert_eq!(
            s.write_file(&file, b"mine", Some(&new)).await,
            Err(RemoteError::Conflict)
        );
        assert_eq!(
            std::fs::read_to_string(d.join("it's.txt")).unwrap(),
            "other change, longer"
        );
        // Without a stamp (user chose to overwrite) it goes through, leaving no temp files.
        s.write_file(&file, b"mine", None).await.unwrap();
        assert_eq!(std::fs::read_to_string(d.join("it's.txt")).unwrap(), "mine");
        assert!(!std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains("sennit-tmp")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn save_keeps_permissions_and_creates_new_files() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("perm");
        let s = Session::local();
        let f = d.join("run.sh");
        std::fs::write(&f, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o750)).unwrap();
        s.write_file(&f.to_string_lossy(), b"#!/bin/sh\necho hi\n", None)
            .await
            .unwrap();
        let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o750);
        let fresh = d.join("new.txt");
        s.write_file(&fresh.to_string_lossy(), b"x", None)
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "x");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn searches_text_files_only_and_skips_ignored_folders() {
        let d = tmp("search");
        let s = Session::local();
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        std::fs::create_dir_all(d.join("node_modules/x")).unwrap();
        std::fs::write(d.join("src/a:12 b.rs"), "one\nFind Me here\nthree\n").unwrap();
        std::fs::write(d.join("src/deep/c.txt"), "no match\nfind me again\n").unwrap();
        std::fs::write(d.join("node_modules/x/n.js"), "find me in ignored\n").unwrap();
        std::fs::write(d.join("bin.dat"), b"find me\0\x01\x02binary").unwrap();
        let root = d.to_string_lossy().into_owned();

        let (hits, cut) = s
            .search(&root, "FIND me", SearchOptions::default(), 50)
            .await
            .unwrap();
        assert!(!cut);
        let got: Vec<_> = hits
            .iter()
            .map(|h| {
                (
                    h.path.trim_start_matches(&root).to_string(),
                    h.line,
                    h.text.clone(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("/src/a:12 b.rs".to_string(), 1, "Find Me here".to_string()),
                (
                    "/src/deep/c.txt".to_string(),
                    1,
                    "find me again".to_string()
                ),
            ]
        );
        // The limit cuts the list and says so.
        let (hits, cut) = s
            .search(&root, "find me", SearchOptions::default(), 1)
            .await
            .unwrap();
        assert_eq!((hits.len(), cut), (1, true));
        // No match is not an error; special characters are literal.
        let any = SearchOptions::default();
        assert_eq!(
            s.search(&root, "a.*b(", any, 5).await.unwrap(),
            (vec![], false)
        );
        assert!(s
            .search(&format!("{root}/nope"), "x", any, 5)
            .await
            .is_err());
        // Match case, whole words and regular expressions.
        let count = |q: &'static str, case, word, regex| {
            let (s, root) = (&s, &root);
            async move {
                let o = SearchOptions { case, word, regex };
                s.search(root, q, o, 50).await.unwrap().0.len()
            }
        };
        assert_eq!(count("Find", true, false, false).await, 1);
        assert_eq!(count("fin", false, true, false).await, 0);
        assert_eq!(count("find", false, true, false).await, 2);
        assert_eq!(count("(here|again)$", false, false, true).await, 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn too_large_and_missing_files() {
        let d = tmp("big");
        let s = Session::local();
        std::fs::write(d.join("big"), vec![b'a'; 100]).unwrap();
        assert_eq!(
            s.read_file(&d.join("big").to_string_lossy(), 10).await,
            Err(RemoteError::TooLarge)
        );
        assert!(matches!(
            s.read_file(&d.join("none").to_string_lossy(), 10).await,
            Err(RemoteError::Failed(_))
        ));
        assert!(s.list_dir(&d.join("none").to_string_lossy()).await.is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn create_rename_delete() {
        let d = tmp("ops");
        let s = Session::local();
        let p = |n: &str| d.join(n).to_string_lossy().into_owned();
        s.create_dir(&p("a b")).await.unwrap();
        s.create_file(&p("a b/f.txt")).await.unwrap();
        assert_eq!(
            s.create_file(&p("a b/f.txt")).await,
            Err(RemoteError::Exists)
        );
        assert_eq!(s.create_dir(&p("a b")).await, Err(RemoteError::Exists));
        s.copy(&p("a b/f.txt"), &p("a b/copy.txt")).await.unwrap();
        assert_eq!(
            s.copy(&p("a b/f.txt"), &p("a b/copy.txt")).await,
            Err(RemoteError::Exists)
        );
        s.create_dir(&p("a b/sub")).await.unwrap();
        s.create_file(&p("a b/sub/inner.txt")).await.unwrap();
        s.copy(&p("a b/sub"), &p("a b/sub2")).await.unwrap();
        assert!(
            d.join("a b/sub2/inner.txt").exists(),
            "folders copy recursively"
        );
        s.rename(&p("a b/f.txt"), &p("a b/g.txt")).await.unwrap();
        s.create_file(&p("a b/h.txt")).await.unwrap();
        assert_eq!(
            s.rename(&p("a b/g.txt"), &p("a b/h.txt")).await,
            Err(RemoteError::Exists)
        );
        s.delete(&p("a b")).await.unwrap();
        assert!(!d.join("a b").exists());
        assert!(s.delete("/").await.is_err());
        let home = s.resolve_dir("~").await.unwrap();
        assert!(home.starts_with('/'));
        assert!(s.resolve_dir("/definitely/not/here").await.is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
