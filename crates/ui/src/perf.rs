//! Developer aid: with `SENNIT_PROFILE=1` in a debug build, slow steps print how long
//! they took to stderr. Compiled out of release builds.

/// Prints the time since creation, if it was at least `min_ms`, when dropped.
pub struct Timer {
    #[cfg(debug_assertions)]
    label: &'static str,
    #[cfg(debug_assertions)]
    start: std::time::Instant,
    #[cfg(debug_assertions)]
    min_ms: u128,
}

#[cfg(debug_assertions)]
fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("SENNIT_PROFILE").is_some())
}

/// Starts timing `label`; reported on drop when it took at least `min_ms`.
pub fn timer(label: &'static str, min_ms: u128) -> Option<Timer> {
    #[cfg(debug_assertions)]
    if enabled() {
        return Some(Timer {
            label,
            start: std::time::Instant::now(),
            min_ms,
        });
    }
    let _ = (label, min_ms);
    None
}

#[cfg(debug_assertions)]
impl Drop for Timer {
    fn drop(&mut self) {
        let ms = self.start.elapsed().as_millis();
        if ms >= self.min_ms {
            eprintln!("[perf] {} took {} ms", self.label, ms);
        }
    }
}
