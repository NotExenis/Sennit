//! Follows the sound while it is recorded: how loud it is, and whether someone spoke and stopped.
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Loudness is judged per part of this many milliseconds.
const PART_MS: u32 = 50;
/// Never taken for speech, however quiet the room is.
const QUIET: f32 = 0.004;
/// Speech is at least this much louder than the room.
const ABOVE_ROOM: f32 = 3.0;
/// Shorter sounds are a click or a cough.
const SPEECH_MS: u32 = 200;

/// What the microphone hears now; written by the recording, read by the app.
#[derive(Default)]
pub struct Ear {
    level: AtomicU32,
    loud_ms: AtomicU32,
    quiet_ms: AtomicU32,
}

/// See `Recorder::hearing`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hearing {
    /// How loud it is now, 0 to 1.
    pub level: f32,
    /// Someone has spoken since the recording started.
    pub spoke: bool,
    /// How long it has been quiet.
    pub quiet: Duration,
}

impl Ear {
    pub fn hearing(&self) -> Hearing {
        Hearing {
            level: f32::from_bits(self.level.load(Ordering::Relaxed)),
            spoke: self.loud_ms.load(Ordering::Relaxed) >= SPEECH_MS,
            quiet: Duration::from_millis(self.quiet_ms.load(Ordering::Relaxed).into()),
        }
    }
}

/// Feeds an `Ear`. Belongs to the thread that records.
pub struct Listener {
    ear: Arc<Ear>,
    /// Samples in one part.
    part: usize,
    sum: f32,
    count: usize,
    /// How loud the room is without speech.
    room: f32,
}

impl Listener {
    pub fn new(ear: Arc<Ear>, rate: u32) -> Self {
        Self {
            ear,
            part: (rate * PART_MS / 1000).max(1) as usize,
            sum: 0.0,
            count: 0,
            room: QUIET / ABOVE_ROOM,
        }
    }

    pub fn hear(&mut self, sample: f32) {
        self.sum += sample * sample;
        self.count += 1;
        if self.count < self.part {
            return;
        }
        let loud = (self.sum / self.count as f32).sqrt();
        (self.sum, self.count) = (0.0, 0);
        // Down at once, up slowly: words do not become the room, a fan that starts does.
        self.room = if loud < self.room {
            loud
        } else {
            self.room + (loud - self.room) * 0.01
        };
        let ear = &self.ear;
        // Speech is about 0.01 to 0.2; the root spreads that over the scale.
        let level = (loud * 4.0).sqrt().min(1.0);
        ear.level.store(level.to_bits(), Ordering::Relaxed);
        if loud > QUIET.max(self.room * ABOVE_ROOM) {
            ear.loud_ms.fetch_add(PART_MS, Ordering::Relaxed);
            ear.quiet_ms.store(0, Ordering::Relaxed);
        } else {
            ear.quiet_ms.fetch_add(PART_MS, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sound of this loudness, in milliseconds at 16 kHz.
    fn play(l: &mut Listener, loud: f32, ms: usize) {
        for i in 0..ms * 16 {
            l.hear(if i % 2 == 0 { loud } else { -loud });
        }
    }

    #[test]
    fn notices_speech_and_the_pause_after_it() {
        let ear = Arc::new(Ear::default());
        let mut l = Listener::new(ear.clone(), 16_000);
        play(&mut l, 0.001, 1000);
        assert!(!ear.hearing().spoke);
        play(&mut l, 0.05, 1500);
        let now = ear.hearing();
        assert!(now.spoke && now.quiet.is_zero() && now.level > 0.3);
        play(&mut l, 0.001, 900);
        assert_eq!(ear.hearing().quiet, Duration::from_millis(900));
    }

    #[test]
    fn a_click_is_not_speech_and_a_noisy_room_is_quiet() {
        let ear = Arc::new(Ear::default());
        let mut l = Listener::new(ear.clone(), 16_000);
        play(&mut l, 0.5, 50);
        play(&mut l, 0.001, 500);
        assert!(!ear.hearing().spoke);

        let ear = Arc::new(Ear::default());
        let mut l = Listener::new(ear.clone(), 16_000);
        // A fan, a sentence, and the fan again.
        play(&mut l, 0.012, 6000);
        play(&mut l, 0.012, 1000);
        assert!(ear.hearing().quiet >= Duration::from_millis(900));
        play(&mut l, 0.1, 2000);
        play(&mut l, 0.012, 1000);
        let now = ear.hearing();
        assert!(
            now.spoke && now.quiet >= Duration::from_millis(900),
            "{now:?}"
        );
    }
}
