//! The speech model: one fixed file, checked against a hash built into the app.
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Shown before the download.
pub const HOST: &str = "huggingface.co";

/// A speech model. Each address names one revision, so the file behind it cannot change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Model {
    /// NVIDIA's Parakeet TDT 0.6B v3, compressed (CC BY 4.0). It finds out itself which of its 25
    /// European languages is spoken.
    #[default]
    Parakeet,
    /// OpenAI's Whisper "small" for all languages, compressed (MIT license). Slower, and it makes more
    /// mistakes: only for languages that Parakeet does not know.
    Whisper,
}

/// Languages Parakeet knows.
const PARAKEET: [&str; 25] = [
    "bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "hr", "hu", "it", "lt", "lv", "mt",
    "nl", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "uk",
];

impl Model {
    /// The one for a language code, or for `auto`.
    pub fn for_language(language: &str) -> Self {
        if language == "auto" || PARAKEET.contains(&language) {
            Self::Parakeet
        } else {
            Self::Whisper
        }
    }

    fn url(self) -> &'static str {
        match self {
            Self::Parakeet => "https://huggingface.co/ggml-org/parakeet-GGUF/resolve/35156454d1a39de06863303dd209fd2bed6ee079/ggml-parakeet-tdt-0.6b-v3-q4_k.bin",
            Self::Whisper => "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q5_1.bin",
        }
    }

    fn sha256(self) -> &'static str {
        match self {
            Self::Parakeet => "8b205b8b39c6535e153de6fb11c51db46125d45c4f16ba496fe41a0fe71b885e",
            Self::Whisper => "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        }
    }

    /// Bytes to download.
    pub fn size(self) -> u64 {
        match self {
            Self::Parakeet => 415_611_879,
            Self::Whisper => 190_085_487,
        }
    }

    /// Where it is kept. It is only there once it was checked.
    pub fn path(self, dir: &Path) -> PathBuf {
        dir.join(match self {
            Self::Parakeet => "parakeet-tdt-0.6b-v3-q4_k.bin",
            Self::Whisper => "ggml-small-q5_1.bin",
        })
    }

    pub fn installed(self, dir: &Path) -> bool {
        std::fs::metadata(self.path(dir)).is_ok_and(|m| m.is_file() && m.len() == self.size())
    }

    /// Downloads and checks it with the system's `curl`. `progress` gets the bytes so far;
    /// setting `cancel` stops it. Blocks until done.
    pub fn download(
        self,
        dir: &Path,
        cancel: &AtomicBool,
        progress: impl Fn(u64),
    ) -> Result<(), String> {
        fetch(self.url(), self.sha256(), &self.path(dir), cancel, progress)
    }
}

fn fetch(
    url: &str,
    sha256: &str,
    file: &Path,
    cancel: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<(), String> {
    let dir = file.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
    // Two windows may download at once.
    let part = dir.join(format!("model-{}.part", std::process::id()));
    let result = curl(url, &part, cancel, progress).and_then(|()| {
        if hash(&part).map_err(|e| format!("could not check the download: {e}"))? != sha256 {
            return Err("the downloaded file is not the expected one, so it was deleted".into());
        }
        std::fs::rename(&part, file).map_err(|e| format!("could not store the model: {e}"))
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
        .args(["--speed-limit", "1000", "--max-filesize", "500000000", "-o"])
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
    fn languages_get_the_model_that_knows_them() {
        for known in ["auto", "en", "nl", "uk"] {
            assert_eq!(Model::for_language(known), Model::Parakeet, "{known}");
        }
        for other in ["tr", "zh", "ja", "ko"] {
            assert_eq!(Model::for_language(other), Model::Whisper, "{other}");
        }
    }

    #[test]
    fn only_the_expected_file_is_kept() {
        let dir = std::env::temp_dir().join(format!("sennit-model-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (source, file) = (dir.join("source"), Model::Whisper.path(&dir));
        std::fs::write(&source, "hello").unwrap();
        let url = format!("file://{}", source.display());
        let good = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let go = AtomicBool::new(false);
        assert!(fetch(&url, Model::Whisper.sha256(), &file, &go, |_| ()).is_err());
        assert!(!file.exists());
        assert!(fetch(&url, good, &file, &AtomicBool::new(true), |_| ()).is_err());
        assert!(!file.exists());
        fetch(&url, good, &file, &go, |_| ()).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"hello");
        assert!(!Model::Whisper.installed(&dir), "the size is checked too");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            2,
            "nothing left over"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
