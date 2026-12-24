//! Talking to the agent: records the microphone, turns speech into text on this computer, and
//! reads text aloud with the system's voice. Recordings stay in memory and are never saved or sent.
//! The speech model is downloaded once, only when the user agrees to it (`model::download`).
mod ear;
pub mod model;
mod parakeet;
mod record;
mod speak;
mod text;

pub use ear::Hearing;
use model::Model;
use parakeet::Parakeet;
pub use record::Recorder;
pub use speak::Speech;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
// Only linked: it has the engine that Parakeet uses too.
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};
use whisper_rs_sys as _;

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

/// Turns a recording into text with `model` in the folder `dir`. `language` is a code such as `en`,
/// or `auto`. Can take a second or more: call it off the UI thread. Empty when nothing was said.
pub fn transcribe(
    model: Model,
    dir: &Path,
    samples: &[f32],
    language: &str,
) -> Result<String, String> {
    if !supported() {
        return Err("this processor is too old for speech recognition (it needs AVX2)".into());
    }
    // Half a second is a slip of the finger, and the model makes up words for silence.
    if samples.len() < RATE as usize / 2 || is_silent(samples) {
        return Ok(String::new());
    }
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let threads = (threads / 2).clamp(1, 8) as i32;
    // The models expect at least a second.
    let mut samples = samples.to_vec();
    samples.resize(samples.len().max(RATE as usize * 11 / 10), 0.0);
    let mut engine = loaded(model, dir)?;
    let heard = match engine.as_mut().map(|(_, engine)| engine) {
        Some(Engine::Parakeet(parakeet)) => {
            let mut heard = Vec::new();
            for part in parts(&samples) {
                heard.push(parakeet.run(part, threads)?);
            }
            heard.join(" ")
        }
        Some(Engine::Whisper(whisper)) => whisper_hears(whisper, &samples, language, threads)?,
        None => return Err("the speech model is not loaded".into()),
    };
    Ok(text::heard(&heard))
}

fn whisper_hears(
    context: &WhisperContext,
    samples: &[f32],
    language: &str,
    threads: i32,
) -> Result<String, String> {
    let failed = |e| format!("speech recognition failed: {e}");
    let mut state = context.create_state().map_err(failed)?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_language(Some(language));
    params.set_n_threads(threads);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_no_timestamps(true);
    params.set_suppress_nst(true);
    // It looks at 30 seconds whatever is said; for a short sentence most of that is empty.
    params.set_audio_ctx(needed_context(samples.len()));
    state.full(params, samples).map_err(failed)?;
    Ok(state.as_iter().map(|s| s.to_string()).collect())
}

/// Loads the model ahead of time, while someone is still speaking.
pub fn get_ready(model: Model, dir: &Path) {
    if supported() {
        drop(loaded(model, dir));
    }
}

enum Engine {
    Parakeet(Parakeet),
    Whisper(WhisperContext),
}

type Kept = Option<(PathBuf, Engine)>;

/// The model, kept for the next sentence: loading it is a good part of the wait. Only one is kept,
/// and only one sentence is worked out at a time.
fn loaded(model: Model, dir: &Path) -> Result<MutexGuard<'static, Kept>, String> {
    static KEPT: Mutex<Kept> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let file = model.path(dir);
    if kept.as_ref().is_some_and(|(path, _)| *path == file) {
        return Ok(kept);
    }
    // First makes room for the new one.
    *kept = None;
    // Without this the engine writes its internals to the terminal.
    whisper_rs::install_logging_hooks();
    let engine = match model {
        Model::Parakeet => Engine::Parakeet(Parakeet::load(&file)?),
        Model::Whisper => {
            let params = WhisperContextParameters::default();
            let context = WhisperContext::new_with_params(&file, params)
                .map_err(|e| format!("speech recognition failed: {e}"))?;
            Engine::Whisper(context)
        }
    };
    *kept = Some((file, engine));
    Ok(kept)
}

/// How much of the model's 30 seconds (1500 steps, 50 a second) this many samples need, with room
/// to spare: with too little it starts to repeat itself.
fn needed_context(samples: usize) -> i32 {
    let steps = samples * 50 / RATE as usize;
    (steps + steps / 4 + 128).clamp(512, 1500) as i32
}

/// Cuts a long recording into pieces of at most 25 seconds, each at the quietest moment of its last
/// ten: what Parakeet needs grows much faster than the length.
fn parts(samples: &[f32]) -> Vec<&[f32]> {
    const SECOND: usize = RATE as usize;
    const MOMENT: usize = SECOND / 5;
    let mut parts = Vec::new();
    let mut rest = samples;
    while rest.len() > 25 * SECOND {
        let loudness = |at: &usize| rest[*at..at + MOMENT].iter().map(|s| s.abs()).sum::<f32>();
        let quietest = (15 * SECOND..25 * SECOND - MOMENT)
            .step_by(MOMENT / 4)
            .min_by(|a, b| loudness(a).total_cmp(&loudness(b)));
        let cut = quietest.unwrap_or(20 * SECOND) + MOMENT / 2;
        let (part, after) = rest.split_at(cut);
        parts.push(part);
        rest = after;
    }
    parts.push(rest);
    parts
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
    fn long_recordings_are_cut_where_it_is_quiet() {
        let second = RATE as usize;
        let mut long = vec![0.2; 40 * second];
        long[18 * second..19 * second].fill(0.0);
        let cut = parts(&long);
        assert_eq!(cut.len(), 2);
        assert!((18 * second..19 * second).contains(&cut[0].len()));
        assert_eq!(cut.iter().map(|p| p.len()).sum::<usize>(), long.len());
        assert_eq!(parts(&long[..25 * second]).len(), 1);
    }

    #[test]
    fn silence_needs_no_model() {
        let none = Path::new("/nonexistent");
        assert_eq!(
            transcribe(Model::Parakeet, none, &[0.0; 32_000], "en"),
            Ok(String::new())
        );
        assert_eq!(
            transcribe(Model::Parakeet, none, &[0.5; 100], "en"),
            Ok(String::new())
        );
        let mut word = vec![0.0; 32_000];
        word[16_000..18_000].fill(0.1);
        assert!(!is_silent(&word));
        assert!(transcribe(Model::Parakeet, none, &word, "en").is_err());
    }
}
