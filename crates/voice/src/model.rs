//! The speech model: one fixed file, checked against a hash built into the app.
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// whisper.cpp's "small" model for all languages, compressed (MIT license). The address names one
/// revision, so the file behind it cannot change.
const URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q5_1.bin";
const SHA256: &str = "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb";
pub const SIZE: u64 = 190_085_487;
/// Shown before the download.
pub const HOST: &str = "huggingface.co";

/// Where the model is kept. It is only there once it was checked.
pub fn path(dir: &Path) -> PathBuf {
    dir.join("ggml-small-q5_1.bin")
}

pub fn installed(dir: &Path) -> bool {
    std::fs::metadata(path(dir)).is_ok_and(|m| m.is_file() && m.len() == SIZE)
}

/// Downloads and checks the model with the system's `curl`. `progress` gets the bytes so far;
/// setting `cancel` stops it. Blocks until done.
pub fn download(dir: &Path, cancel: &AtomicBool, progress: impl Fn(u64)) -> Result<(), String> {
    fetch(URL, SHA256, dir, cancel, progress)
}

fn fetch(
    url: &str,
    sha256: &str,
    dir: &Path,
    cancel: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
    // Two windows may download at once.
    let part = dir.join(format!("model-{}.part", std::process::id()));
    let result = curl(url, &part, cancel, progress).and_then(|()| {
        if hash(&part).map_err(|e| format!("could not check the download: {e}"))? != sha256 {
            return Err("the downloaded file is not the expected one, so it was deleted".into());
        }
        std::fs::rename(&part, path(dir)).map_err(|e| format!("could not store the model: {e}"))
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

fn curl(url: &str, dest: &Path, cancel: &AtomicBool, progress: impl Fn(u64)) -> Result<(), String> {
    let mut child = crate::program("curl")
        .args([
            "-fsSL",
            "--proto",
            if cfg!(test) { "=https,file" } else { "=https" },
            "--proto-redir",
            "=https",
        ])
        .args(["--connect-timeout", "20", "--speed-time", "60"])
        .args(["--speed-limit", "1000", "--max-filesize", "200000000", "-o"])
        .arg(dest)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run curl ({e})"))?;
    let status = loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => return Err(e.to_string()),
        }
        progress(std::fs::metadata(dest).map_or(0, |m| m.len()));
        std::thread::sleep(Duration::from_millis(200));
    };
    if status.success() {
        return Ok(());
    }
    let mut why = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut why);
    }
    let why = why.trim().lines().last().unwrap_or("no reason given");
    Err(format!("the download failed: {why}"))
}

fn hash(file: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(file)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    let hex = hasher.finalize();
    Ok(hex.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_the_expected_file_is_kept() {
        let dir = std::env::temp_dir().join(format!("sennit-model-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("source");
        std::fs::write(&source, "hello").unwrap();
        let url = format!("file://{}", source.display());
        let good = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let go = AtomicBool::new(false);
        assert!(fetch(&url, SHA256, &dir, &go, |_| ()).is_err());
        assert!(!path(&dir).exists());
        assert!(fetch(&url, good, &dir, &AtomicBool::new(true), |_| ()).is_err());
        assert!(!path(&dir).exists());
        fetch(&url, good, &dir, &go, |_| ()).unwrap();
        assert_eq!(std::fs::read(path(&dir)).unwrap(), b"hello");
        assert!(!installed(&dir), "the size is checked too");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            2,
            "nothing left over"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
