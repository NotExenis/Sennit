//! The messages that wait until the program reads them.
use crate::io::line;
use crate::messages::{PointerKind, ToProgram};
use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::Notify;

/// With this many bytes waiting, mouse moves, scrolling and sizes are merged.
const MERGE_FROM: usize = 64 * 1024;
/// With this many, nothing more is taken.
const FULL: usize = 4 * 1024 * 1024;
/// After this long without reading, the program counts as stuck.
const PATIENCE: Duration = Duration::from_secs(60);
/// Written at once, so that slow reading is told apart from none.
const CHUNK: usize = 16 * 1024;

#[derive(Default)]
pub(super) struct Queue {
    waiting: Mutex<Waiting>,
    changed: Notify,
}

#[derive(Default)]
struct Waiting {
    /// Each line, with its message if it can be merged.
    lines: VecDeque<(Option<ToProgram>, Vec<u8>)>,
    bytes: usize,
    closed: bool,
}

impl Queue {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the message was taken.
    pub(super) fn push(&self, message: &ToProgram) -> bool {
        let taken = self.waiting().push(message);
        self.changed.notify_one();
        taken
    }

    /// Adds `bye`, and takes nothing after it.
    pub(super) fn bye(&self) {
        let mut waiting = self.waiting();
        if !waiting.closed {
            waiting.add(None, line(&ToProgram::Bye));
            waiting.closed = true;
        }
        drop(waiting);
        self.changed.notify_one();
    }

    /// The next line, or `None` after `bye`.
    async fn next(&self) -> Option<Vec<u8>> {
        loop {
            {
                let mut waiting = self.waiting();
                if let Some((_, line)) = waiting.lines.pop_front() {
                    waiting.bytes -= line.len();
                    return Some(line);
                }
                if waiting.closed {
                    return None;
                }
            }
            self.changed.notified().await;
        }
    }

    /// Writes the messages as the program reads them, until `bye` or an error. `stuck` is told
    /// when it stops reading, and when it goes on.
    pub(super) async fn write<F: Future<Output = ()>>(
        &self,
        mut to: impl AsyncWrite + Unpin,
        stuck: impl Fn(bool) -> F,
    ) {
        while let Some(line) = self.next().await {
            for chunk in line.chunks(CHUNK) {
                let written = async {
                    to.write_all(chunk).await?;
                    to.flush().await
                };
                tokio::pin!(written);
                let written = match tokio::time::timeout(PATIENCE, &mut written).await {
                    Ok(written) => written,
                    Err(_) => {
                        stuck(true).await;
                        let written = written.await;
                        if written.is_ok() {
                            stuck(false).await;
                        }
                        written
                    }
                };
                if written.is_err() {
                    *self.waiting() = Waiting {
                        closed: true,
                        ..Default::default()
                    };
                    return;
                }
            }
        }
    }
}

impl Waiting {
    fn push(&mut self, message: &ToProgram) -> bool {
        if self.closed {
            return false;
        }
        let mut message = message.clone();
        if self.bytes >= MERGE_FROM {
            if let Some((at, merged)) = self.merge(&message) {
                if let Some((_, old)) = self.lines.remove(at) {
                    self.bytes -= old.len();
                }
                message = merged;
            }
        }
        let line = line(&message);
        if self.bytes + line.len() > FULL {
            return false;
        }
        let merges = matches!(
            message,
            ToProgram::Pointer {
                kind: PointerKind::Move,
                ..
            } | ToProgram::Wheel { .. }
                | ToProgram::Size { .. }
        );
        self.add(merges.then_some(message), line);
        true
    }

    fn add(&mut self, message: Option<ToProgram>, line: Vec<u8>) {
        self.bytes += line.len();
        self.lines.push_back((message, line));
    }

    /// The waiting message that `new` replaces, and what to send for both. Looks back only to the
    /// last message of another kind: a move must not pass a click.
    fn merge(&self, new: &ToProgram) -> Option<(usize, ToProgram)> {
        use ToProgram::{Pointer, Size, Wheel};
        if !matches!(
            new,
            Pointer {
                kind: PointerKind::Move,
                ..
            } | Wheel { .. }
                | Size { .. }
        ) {
            return None;
        }
        for (at, (old, _)) in self.lines.iter().enumerate().rev() {
            match (old.as_ref()?, new) {
                (Pointer { .. }, Pointer { .. }) | (Size { .. }, Size { .. }) => {
                    return Some((at, new.clone()))
                }
                (
                    Wheel {
                        dx, dy, mods: held, ..
                    },
                    Wheel {
                        x,
                        y,
                        dx: more_x,
                        dy: more_y,
                        mods,
                    },
                ) if held == mods => {
                    let both = Wheel {
                        x: *x,
                        y: *y,
                        dx: dx + more_x,
                        dy: dy + more_y,
                        mods: *mods,
                    };
                    return Some((at, both));
                }
                _ => {}
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::Mods;
    use tokio::io::AsyncReadExt;

    fn pointer(kind: PointerKind, x: f32) -> ToProgram {
        ToProgram::Pointer {
            kind,
            x,
            y: 0.,
            button: None,
            clicks: 0,
            mods: Mods::default(),
        }
    }

    fn wheel(dy: f32, ctrl: bool) -> ToProgram {
        ToProgram::Wheel {
            x: 0.,
            y: 0.,
            dx: 0.,
            dy,
            mods: Mods {
                ctrl,
                ..Default::default()
            },
        }
    }

    fn size(width: u32) -> ToProgram {
        ToProgram::Size {
            width,
            height: 1,
            scale: 1.,
        }
    }

    /// A queue in which merging has begun, and how many lines that took.
    fn behind() -> (Queue, usize) {
        let queue = Queue::default();
        let text = "a".repeat(MERGE_FROM);
        assert!(queue.push(&ToProgram::Text { text }));
        (queue, 1)
    }

    fn after(queue: &Queue, first: usize) -> Vec<ToProgram> {
        let waiting = queue.waiting();
        let read = |(_, line): &(_, Vec<u8>)| serde_json::from_slice(line).unwrap();
        waiting.lines.iter().skip(first).map(read).collect()
    }

    #[test]
    fn a_program_that_keeps_up_gets_every_move() {
        let queue = Queue::default();
        let all: Vec<_> = (0..50)
            .map(|x| pointer(PointerKind::Move, x as f32))
            .collect();
        assert!(all.iter().all(|m| queue.push(m)));
        assert_eq!(after(&queue, 0), all);
    }

    #[test]
    fn moves_wheel_and_size_are_merged_when_it_is_behind() {
        let (queue, first) = behind();
        for i in 0..1000 {
            assert!(queue.push(&pointer(PointerKind::Move, i as f32)));
            assert!(queue.push(&wheel(1., false)));
            assert!(queue.push(&size(i)));
        }
        assert_eq!(
            after(&queue, first),
            [
                pointer(PointerKind::Move, 999.),
                wheel(1000., false),
                size(999)
            ]
        );
    }

    #[test]
    fn nothing_moves_past_a_click_or_other_keys() {
        let (queue, first) = behind();
        let all = [
            pointer(PointerKind::Move, 1.),
            pointer(PointerKind::Down, 1.),
            pointer(PointerKind::Move, 2.),
            pointer(PointerKind::Up, 2.),
            wheel(1., false),
            wheel(1., true),
        ];
        assert!(all.iter().all(|m| queue.push(m)));
        assert_eq!(after(&queue, first), all);
    }

    #[test]
    fn it_is_limited_by_bytes_but_always_takes_bye() {
        let queue = Queue::default();
        let text = ToProgram::Text {
            text: "a".repeat(100_000),
        };
        let taken = (0..1000).filter(|_| queue.push(&text)).count();
        assert_eq!(taken, FULL / line(&text).len());
        queue.bye();
        queue.bye();
        assert!(!queue.push(&ToProgram::Shown));
        assert_eq!(after(&queue, taken), [ToProgram::Bye]);
        let waiting = queue.waiting();
        let bytes: usize = waiting.lines.iter().map(|(_, l)| l.len()).sum();
        assert_eq!(waiting.bytes, bytes);
    }

    #[tokio::test(start_paused = true)]
    async fn says_when_the_program_stops_reading_and_when_it_goes_on() {
        let queue = Queue::default();
        let long = ToProgram::Text {
            text: "a".repeat(CHUNK * 3),
        };
        queue.push(&long);
        queue.bye();
        let (app, mut program) = tokio::io::duplex(1024);
        let (told, mut tell) = tokio::sync::mpsc::unbounded_channel();
        let start = tokio::time::Instant::now();
        let write = queue.write(app, |stuck| {
            let _ = told.send((stuck, start.elapsed().as_secs()));
            std::future::ready(())
        });
        let read = async {
            tokio::time::sleep(Duration::from_secs(90)).await;
            let mut all = Vec::new();
            program.read_to_end(&mut all).await.unwrap();
            all
        };
        let (_, all) = tokio::join!(write, read);
        assert_eq!(all, [line(&long), line(&ToProgram::Bye)].concat());
        assert_eq!(tell.recv().await, Some((true, 60)));
        assert_eq!(tell.recv().await, Some((false, 90)));
        assert!(tell.try_recv().is_err());
    }
}
