//! Reads text aloud with the system's own voice.
use crate::text;
use std::io::Write;
use std::process::{Child, Command, Stdio};

/// Speech in progress. Dropping it stops it.
pub struct Speech(Child);

impl Speech {
    /// Starts reading `reply` (Markdown) aloud; `None` when there is nothing to say.
    /// `language` is a code such as `en`, or `auto` for the system's.
    pub fn start(reply: &str, language: &str) -> Result<Option<Self>, String> {
        let text = text::spoken(reply);
        if text.is_empty() {
            return Ok(None);
        }
        let mut last = String::from("no voice found");
        for mut command in voices(language) {
            let child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            match child {
                Ok(mut child) => {
                    // A few KB at most, which the pipe takes without waiting.
                    if let Some(mut input) = child.stdin.take() {
                        let _ = input.write_all(text.as_bytes());
                    }
                    return Ok(Some(Self(child)));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => last = e.to_string(),
            }
        }
        if cfg!(target_os = "linux") {
            last = "install espeak-ng or speech-dispatcher to hear replies".into();
        }
        Err(last)
    }

    pub fn is_done(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for Speech {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(target_os = "linux")]
fn voices(language: &str) -> Vec<Command> {
    let mut espeak = crate::program("espeak-ng");
    espeak.arg("--stdin");
    if language != "auto" {
        espeak.args(["-v", language]);
    }
    vec![espeak]
}

#[cfg(target_os = "macos")]
fn voices(_: &str) -> Vec<Command> {
    // The voice the user picked in System Settings.
    let mut say = crate::program("say");
    say.args(["-f", "-"]);
    vec![say]
}

#[cfg(windows)]
fn voices(_: &str) -> Vec<Command> {
    const SCRIPT: &str = "[Console]::InputEncoding = [Text.Encoding]::UTF8; \
        Add-Type -AssemblyName System.Speech; \
        (New-Object System.Speech.Synthesis.SpeechSynthesizer).Speak([Console]::In.ReadToEnd())";
    let mut shell = crate::program("powershell.exe");
    shell.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT]);
    vec![shell]
}
