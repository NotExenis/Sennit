//! Prints what is said in a recording (WAV, 16 kHz, mono, 16 bit). It never opens the microphone.
//! `cargo run -p voice --example dictate -- <folder of the models> <language> <file.wav>`
use voice::model::Model;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = args.first().ok_or("give the folder of the models")?;
    let language = args.get(1).ok_or("give the language, or `auto`")?;
    let file = args.get(2).ok_or("give the recording")?;
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let samples = bytes.get(44..).unwrap_or_default().as_chunks::<2>().0;
    let samples: Vec<f32> = samples
        .iter()
        .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
        .collect();
    let model = Model::for_language(language);
    voice::get_ready(model, dir.as_ref());
    let start = std::time::Instant::now();
    let text = voice::transcribe(model, dir.as_ref(), &samples, language)?;
    println!("{model:?} {:.2?}: {text}", start.elapsed());
    Ok(())
}
