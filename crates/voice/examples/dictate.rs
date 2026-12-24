//! Records a few seconds and prints what was said: `cargo run -p voice --example dictate -- <model> [language] [seconds]`.
fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let model = args.first().ok_or("give the model file")?;
    let language = args.get(1).map_or("auto", String::as_str);
    let seconds = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(5);
    let recorder = voice::Recorder::start()?;
    std::thread::sleep(std::time::Duration::from_secs(seconds));
    let samples = recorder.finish()?;
    println!("{} samples", samples.len());
    println!("{}", voice::transcribe(model.as_ref(), &samples, language)?);
    Ok(())
}
