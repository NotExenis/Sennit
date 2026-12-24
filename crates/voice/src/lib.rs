//! Talking to the agent: records the microphone, turns speech into text on this computer, and
//! reads text aloud with the system's voice. Recordings stay in memory and are never saved or sent.
//! The speech model is downloaded once, only when the user agrees to it (`model::download`).
mod ear;
pub mod model;
mod record;
mod speak;
mod text;

pub use ear::Hearing;
pub use record::Recorder;
pub use speak::Speech;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

/// Samples per second the speech model wants.
const RATE: u32 = 16_000;

/// Runs a program without a console window flashing up on Windows.
fn program(name: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut command = std::process::Command::new(name);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Whether this processor can run the speech engine (see `.cargo/config.toml`).
pub fn supported() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("avx2")
            && std::is_x86_feature_detected!("fma")
            && std::is_x86_feature_detected!("f16c")
    }
    #[cfg(not(target_arch = "x86_64"))]
    true
}

/// Turns a recording into text. `language` is a code such as `en`, or `auto`. Takes a second or
/// more: call it off the UI thread. Empty when nothing was said.
pub fn transcribe(model: &Path, samples: &[f32], language: &str) -> Result<String, String> {
    if !supported() {
        return Err("this processor is too old for speech recognition (it needs AVX2)".into());
    }
    // Half a second is a slip of the finger, and the model makes up words for silence.
    if samples.len() < RATE as usize / 2 || is_silent(samples) {
        return Ok(String::new());
    }
    let failed = |e| format!("speech recognition failed: {e}");
    let context = loaded(model)?;
    let mut state = context.create_state().map_err(failed)?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_language(Some(language));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    params.set_n_threads((threads / 2).clamp(1, 8) as i32);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_no_timestamps(true);
    params.set_suppress_nst(true);
    // It looks at 30 seconds whatever is said; for a short sentence most of that is empty.
    params.set_audio_ctx(needed_context(samples.len()));
    // The model expects at least a second.
    let mut samples = samples.to_vec();
    samples.resize(samples.len().max(RATE as usize * 11 / 10), 0.0);
    state.full(params, &samples).map_err(failed)?;
    let heard: String = state.as_iter().map(|s| s.to_string()).collect();
    Ok(text::heard(&heard))
}

/// Loads the model ahead of time, while someone is still speaking.
pub fn get_ready(model: &Path) {
    if supported() {
        let _ = loaded(model);
    }
}

/// The model, kept for the next sentence: loading it is a good part of the wait.
fn loaded(model: &Path) -> Result<Arc<WhisperContext>, String> {
    static KEPT: Mutex<Option<(PathBuf, Arc<WhisperContext>)>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((path, context)) = kept.as_ref() {
        if path == model {
            return Ok(context.clone());
        }
    }
    // Without this the engine writes its internals to the terminal.
    whisper_rs::install_logging_hooks();
    let context = WhisperContext::new_with_params(model, WhisperContextParameters::default())
        .map_err(|e| format!("speech recognition failed: {e}"))?;
    let context = Arc::new(context);
    *kept = Some((model.to_path_buf(), context.clone()));
    Ok(context)
}

/// How much of the model's 30 seconds (1500 steps, 50 a second) this many samples need, with room
/// to spare: with too little it starts to repeat itself.
fn needed_context(samples: usize) -> i32 {
    let steps = samples * 50 / RATE as usize;
    (steps + steps / 4 + 128).clamp(512, 1500) as i32
}

fn is_silent(samples: &[f32]) -> bool {
    // The loudest tenth of a second counts, so a short word between pauses is heard.
    let loudest = samples
        .chunks(RATE as usize / 10)
        .map(|c| c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32)
        .fold(0.0, f32::max);
    loudest.sqrt() < 0.002
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_sentences_get_all_the_room_there_is() {
        let of = |seconds: usize| needed_context(seconds * RATE as usize);
        assert_eq!((of(1), of(5)), (512, 512));
        assert!(of(10) >= 600 && of(20) > 1200);
        assert_eq!((of(30), of(200)), (1500, 1500));
    }

    #[test]
    fn silence_needs_no_model() {
        let none = Path::new("/nonexistent");
        assert_eq!(transcribe(none, &[0.0; 32_000], "en"), Ok(String::new()));
        assert_eq!(transcribe(none, &[0.5; 100], "en"), Ok(String::new()));
        let mut word = vec![0.0; 32_000];
        word[16_000..18_000].fill(0.1);
        assert!(!is_silent(&word));
        assert!(transcribe(none, &word, "en").is_err());
    }
}
