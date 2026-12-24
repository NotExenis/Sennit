//! Copies of unsaved edits on disk, so a crash or a power cut does not lose them.
//!
//! Every running app has its own folder under `<data>/unsaved/`, held by a file lock the
//! system drops when the process ends, however it ends. A folder nobody holds is from an app
//! that is gone: the next one to start takes its copies over. UI-free so it can be tested.

use crate::encoding::Encoding;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const LOCK: &str = "lock";

/// One file's unsaved text.
#[derive(Debug, Clone, PartialEq)]
pub struct Backup {
    pub path: PathBuf,
    /// The server the file is on (`None` = this computer).
    pub host: Option<String>,
    pub text: String,
    pub encoding: Encoding,
    /// 0-based cursor line and column.
    pub line: u32,
    pub col: u32,
    /// Remote files: the stamp of the version that was edited, for the conflict check.
    pub stamp: Option<String>,
}

impl Backup {
    pub fn key(&self) -> String {
        key(self.host.as_deref(), &self.path)
    }

    fn to_json(&self) -> String {
        json!({
            "path": self.path.to_string_lossy(),
            "host": self.host,
            "text": self.text,
            "encoding": self.encoding.label(),
            "line": self.line,
            "col": self.col,
            "stamp": self.stamp,
        })
        .to_string()
    }

    fn from_json(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        let str_of = |k: &str| v[k].as_str().map(str::to_string);
        let num = |k: &str| v[k].as_u64().and_then(|n| u32::try_from(n).ok());
        Some(Self {
            path: str_of("path").filter(|p| !p.is_empty())?.into(),
            host: str_of("host"),
            text: str_of("text")?,
            encoding: Encoding::from_label(v["encoding"].as_str()?)?,
            line: num("line").unwrap_or(0),
            col: num("col").unwrap_or(0),
            stamp: str_of("stamp"),
        })
    }
}

/// The name a file's copy is stored under (paths can be too long or odd for a file name).
pub fn key(host: Option<&str>, path: &Path) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(host.unwrap_or_default());
    h.update([0]);
    h.update(path.to_string_lossy().as_bytes());
    h.finalize()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// This app's folder of copies.
pub struct Store {
    dir: PathBuf,
    /// Held for as long as the app runs.
    _lock: File,
    /// The window is closing: a write that was still on its way must not come after it.
    closed: bool,
}

impl Store {
    /// Makes this app's folder under `root` and takes over what apps that are gone left
    /// behind. Returns those copies too.
    pub fn open(root: &Path) -> io::Result<(Self, Vec<Backup>)> {
        private_dir(root)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = root.join(format!("{}-{nanos}", std::process::id()));
        private_dir(&dir)?;
        let lock = File::create(dir.join(LOCK))?;
        lock.try_lock().map_err(|e| match e {
            std::fs::TryLockError::Error(e) => e,
            std::fs::TryLockError::WouldBlock => io::ErrorKind::WouldBlock.into(),
        })?;
        let store = Self {
            dir,
            _lock: lock,
            closed: false,
        };
        for e in std::fs::read_dir(root)?.flatten() {
            if e.path() != store.dir && e.file_type().is_ok_and(|t| t.is_dir()) {
                store.adopt(&e.path());
            }
        }
        let found = store.copies();
        Ok((store, found))
    }

    /// Moves the copies out of `old` unless another running app holds it.
    fn adopt(&self, old: &Path) {
        // No lock file: an app that is just starting.
        let Ok(lock) = File::options().write(true).open(old.join(LOCK)) else {
            return;
        };
        if lock.try_lock().is_err() {
            return;
        }
        let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let mut all_moved = true;
        for e in std::fs::read_dir(old).into_iter().flatten().flatten() {
            let (from, to) = (e.path(), self.dir.join(e.file_name()));
            if !is_copy(&from) {
                continue;
            }
            // Two apps had edits in the same file: the newer ones win.
            if modified(&to) > modified(&from) {
                continue;
            }
            all_moved &= std::fs::rename(&from, &to).is_ok();
        }
        // Windows cannot delete the lock file while it is open.
        drop(lock);
        if all_moved {
            let _ = std::fs::remove_dir_all(old);
        }
    }

    fn copies(&self) -> Vec<Backup> {
        let mut out: Vec<Backup> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| is_copy(&e.path()))
            .filter_map(|e| Backup::from_json(&std::fs::read_to_string(e.path()).ok()?))
            .collect();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    /// Writes `changed` and deletes the copies named in `gone`. Returns the keys written.
    pub fn sync(&mut self, changed: &[Backup], gone: &HashSet<String>) -> HashSet<String> {
        if self.closed {
            return HashSet::new();
        }
        self.remove(gone);
        changed
            .iter()
            .filter(|b| self.write(b).is_ok())
            .map(Backup::key)
            .collect()
    }

    fn write(&self, b: &Backup) -> io::Result<()> {
        let to = self.file(&b.key());
        let tmp = to.with_extension("tmp");
        let mut f = private_file(&tmp)?;
        f.write_all(b.to_json().as_bytes())?;
        // Without this a power cut could leave an empty file under the final name.
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &to)
    }

    fn remove(&self, keys: &HashSet<String>) {
        for k in keys {
            let _ = std::fs::remove_file(self.file(k));
        }
    }

    fn file(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }

    /// The window closes and the user gave these edits up. Copies not named here (files on a
    /// server that was not connected) stay for the next start.
    pub fn close(&mut self, gone: &HashSet<String>) {
        self.remove(gone);
        self.closed = true;
    }

    /// The window did not close after all.
    pub fn reopen(&mut self) {
        self.closed = false;
    }
}

fn is_copy(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "json")
}

/// The copies hold the user's text: only they may read them.
fn private_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn private_file(path: &Path) -> io::Result<File> {
    let mut o = File::options();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sennit-test-rec-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn backup(path: &str, text: &str) -> Backup {
        Backup {
            path: path.into(),
            host: None,
            text: text.into(),
            encoding: Encoding::Utf16Le,
            line: 3,
            col: 7,
            stamp: None,
        }
    }

    /// The app is gone. Its lock is let go by hand: programs that other tests start at this
    /// moment hold a copy of it for an instant, which closing the file does not end.
    fn gone(store: Store) {
        store._lock.unlock().unwrap();
    }

    fn keys(b: &[&Backup]) -> HashSet<String> {
        b.iter().map(|b| b.key()).collect()
    }

    #[core::prelude::v1::test]
    fn copies_survive_an_app_that_is_gone() {
        let root = tempdir("crash");
        let (mut a, found) = Store::open(&root).unwrap();
        assert!(found.is_empty());
        let one = backup("/p/one.rs", "héllo\r\n\"x\"");
        let two = Backup {
            host: Some("box".into()),
            stamp: Some("12 34".into()),
            ..backup("/p/one.rs", "")
        };
        assert_eq!(
            a.sync(&[one.clone(), two.clone()], &HashSet::new()),
            keys(&[&one, &two]),
            "the same path on another host is another file"
        );
        // While it runs, another app leaves its copies alone.
        let (b, found) = Store::open(&root).unwrap();
        assert!(found.is_empty());
        gone(b);
        gone(a);
        let (c, mut found) = Store::open(&root).unwrap();
        found.sort_by_key(|b| b.host.clone());
        assert_eq!(found, [one, two]);
        // They now belong to the new app, and a second crash does not lose them either.
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        gone(c);
        assert_eq!(Store::open(&root).unwrap().1.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[core::prelude::v1::test]
    fn saved_and_discarded_edits_are_forgotten() {
        let root = tempdir("gone");
        let (mut a, _) = Store::open(&root).unwrap();
        let (one, two, kept) = (backup("/1", "a"), backup("/2", "b"), backup("/3", "c"));
        a.sync(&[one.clone(), two.clone(), kept.clone()], &HashSet::new());
        a.sync(&[], &keys(&[&one]));
        a.close(&keys(&[&two]));
        // A write that comes after closing is dropped.
        assert!(a.sync(&[two], &HashSet::new()).is_empty());
        a.reopen();
        assert_eq!(
            a.sync(std::slice::from_ref(&one), &HashSet::new()),
            keys(&[&one])
        );
        a.close(&keys(&[&one]));
        gone(a);
        assert_eq!(Store::open(&root).unwrap().1, [kept]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[core::prelude::v1::test]
    fn a_newer_copy_replaces_the_older_one() {
        let root = tempdir("newer");
        let (mut a, _) = Store::open(&root).unwrap();
        a.sync(&[backup("/f", "old")], &HashSet::new());
        std::thread::sleep(std::time::Duration::from_millis(30));
        let (mut b, _) = Store::open(&root).unwrap();
        b.sync(&[backup("/f", "new")], &HashSet::new());
        gone(a);
        gone(b);
        let (_c, found) = Store::open(&root).unwrap();
        assert_eq!(found, [backup("/f", "new")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[core::prelude::v1::test]
    fn only_the_user_can_read_the_copies() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempdir("mode");
        let (mut a, _) = Store::open(&root).unwrap();
        let b = backup("/f", "secret");
        a.sync(std::slice::from_ref(&b), &HashSet::new());
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&a.dir), 0o700);
        assert_eq!(mode(&a.file(&b.key())), 0o600);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[core::prelude::v1::test]
    fn damaged_copies_are_skipped() {
        assert_eq!(Backup::from_json("{"), None);
        assert_eq!(Backup::from_json(r#"{"path":"/a"}"#), None);
        assert_eq!(
            Backup::from_json(r#"{"path":"/a","text":"x","encoding":"UTF-8"}"#).map(|b| b.line),
            Some(0)
        );
    }
}
