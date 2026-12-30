//! Reading and writing messages, with limits on their size.
use crate::limits;
use crate::messages::{self, FromProgram, ToProgram};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

/// The longest line.
pub const MAX_LINE: usize = 1024 * 1024;
/// The most bytes after a line: a raw picture of 4096 x 4096.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;

/// How much more memory a message gets at least, once what it has is full.
const STEP: usize = 256 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("a line is longer than 1 MB")]
    LongLine,
    #[error("{0} bytes are more than a message may have")]
    TooManyBytes(usize),
    /// Where the next message starts is not known after this.
    #[error("a line is not a message ({why}): {line}")]
    NotAMessage { why: String, line: String },
    /// Only this message is lost, see [`ReadError::goes_on`]. `why` is for the program, `line`
    /// the start of the message for its log.
    #[error("{why}")]
    Unusable {
        why: String,
        line: String,
        /// Set if it was a frame, which has to be answered with `Drawn` all the same.
        seq: Option<u64>,
    },
}

impl ReadError {
    /// Whether the messages after this one can still be read.
    pub fn goes_on(&self) -> bool {
        matches!(self, Self::Unusable { .. })
    }
}

/// The next message and its bytes, or `None` at the end. What it returns is within all of
/// [`limits`]. Only pictures, frames and answers have bytes; those of other messages are left out.
pub async fn read<R: AsyncBufRead + Unpin>(
    from: &mut R,
) -> Result<Option<(FromProgram, Vec<u8>)>, ReadError> {
    let mut line = Vec::new();
    let mut limited = (&mut *from).take(MAX_LINE as u64 + 1);
    if limited.read_until(b'\n', &mut line).await? == 0 {
        return Ok(None);
    }
    if line.len() > MAX_LINE {
        return Err(ReadError::LongLine);
    }
    let line = String::from_utf8_lossy(&line);
    let line = line.trim_end();
    let start = || line.chars().take(200).collect();
    let count = messages::count(line).map_err(|e| ReadError::NotAMessage {
        why: e.to_string(),
        line: start(),
    })?;
    if count > MAX_BYTES {
        return Err(ReadError::TooManyBytes(count));
    }
    let unusable = |why| ReadError::Unusable {
        why,
        line: start(),
        seq: frame_seq(line),
    };
    let message = serde_json::from_str(line)
        .map_err(|e| e.to_string())
        .and_then(|m| match limits::check(&m, count) {
            Ok(()) => Ok(m),
            Err(e) => Err(e.to_string()),
        });
    let message = match message {
        Ok(message) => message,
        Err(why) => {
            skip(from, count).await?;
            return Err(unusable(why));
        }
    };
    if !matches!(
        message,
        FromProgram::Image { .. } | FromProgram::Frame { .. } | FromProgram::Answer { .. }
    ) {
        skip(from, count).await?;
        return Ok(Some((message, Vec::new())));
    }
    let bytes = read_bytes(from, count).await?;
    limits::check_bytes(&message, &bytes).map_err(|e| unusable(e.to_string()))?;
    Ok(Some((message, bytes)))
}

/// The number of a frame, also of one with other fields that are wrong.
fn frame_seq(line: &str) -> Option<u64> {
    #[derive(serde::Deserialize)]
    struct Frame {
        r#type: String,
        seq: u64,
    }
    let frame: Frame = serde_json::from_str(line).ok()?;
    (frame.r#type == "frame").then_some(frame.seq)
}

/// Reads `count` bytes. The memory grows with what arrives, not with what was announced.
async fn read_bytes<R: AsyncBufRead + Unpin>(
    from: &mut R,
    count: usize,
) -> std::io::Result<Vec<u8>> {
    let mut from = from.take(count as u64);
    let mut bytes = Vec::new();
    while bytes.len() < count {
        if bytes.len() == bytes.capacity() {
            bytes.reserve_exact(bytes.len().max(STEP).min(count - bytes.len()));
        }
        if from.read_buf(&mut bytes).await? == 0 {
            return Err(cut_off());
        }
    }
    Ok(bytes)
}

/// Reads `count` bytes without keeping them.
async fn skip<R: AsyncBufRead + Unpin>(from: &mut R, count: usize) -> std::io::Result<()> {
    let count = count as u64;
    let skipped = tokio::io::copy_buf(&mut from.take(count), &mut tokio::io::sink()).await?;
    if skipped < count {
        return Err(cut_off());
    }
    Ok(())
}

fn cut_off() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::UnexpectedEof,
        "it ended in the middle of a message",
    )
}

/// A message as a line.
pub fn line(message: &ToProgram) -> Vec<u8> {
    let mut out = serde_json::to_vec(message).unwrap_or_default();
    out.push(b'\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bytes_may_hold_line_ends() {
        let mut data: &[u8] =
            b"{\"type\":\"frame\",\"seq\":1,\"format\":\"bgra\",\"width\":1,\"height\":1,\"bytes\":4}\n\n{\n}{\"type\":\"log\",\"text\":\"b\"}\n";
        let (_, bytes) = read(&mut data).await.unwrap().unwrap();
        assert_eq!(bytes, b"\n{\n}");
        let (next, bytes) = read(&mut data).await.unwrap().unwrap();
        assert_eq!(next, FromProgram::Log { text: "b".into() });
        assert!(bytes.is_empty());
        assert!(read(&mut data).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_line_without_end_is_not_kept_reading() {
        let data = vec![b'x'; MAX_LINE + 10];
        assert!(matches!(
            read(&mut data.as_slice()).await,
            Err(ReadError::LongLine)
        ));
    }

    #[tokio::test]
    async fn a_size_that_is_too_large_reserves_nothing() {
        let mut data: &[u8] =
            b"{\"type\":\"image\",\"id\":\"a\",\"format\":\"png\",\"bytes\":99999999999}\n";
        assert!(matches!(
            read(&mut data).await,
            Err(ReadError::TooManyBytes(_))
        ));
    }

    /// The next message is the log line `after`.
    async fn goes_on(mut data: &[u8]) -> (String, Option<u64>) {
        let error = read(&mut data).await.unwrap_err();
        assert!(error.goes_on(), "{error}");
        let (next, _) = read(&mut data).await.unwrap().unwrap();
        assert_eq!(
            next,
            FromProgram::Log {
                text: "after".into()
            }
        );
        let ReadError::Unusable { why, seq, .. } = error else {
            panic!("{error}");
        };
        (why, seq)
    }

    fn then_log(line: &str, bytes: &[u8]) -> Vec<u8> {
        [
            line.as_bytes(),
            b"\n",
            bytes,
            b"{\"type\":\"log\",\"text\":\"after\"}\n",
        ]
        .concat()
    }

    #[tokio::test]
    async fn an_unusable_message_does_not_stop_the_next() {
        for (line, bytes, text) in [
            (r#"{"type":"view"}"#, 0, "missing field `root`"),
            (r#"{"typ":"view"}"#, 0, "missing field `type`"),
            (r#"{"type":"log","text":5,"bytes":9}"#, 9, "invalid type"),
            (
                r#"{"type":"view","root":{"type":"progress","value":1e999}}"#,
                0,
                "out of range",
            ),
            (
                r#"{"type":"image","id":"a","format":"rgba","bytes":4}"#,
                4,
                "PNG or JPEG",
            ),
            (
                r#"{"type":"image","id":"a","format":"png","bytes":40}"#,
                40,
                "not a PNG",
            ),
            (
                r#"{"type":"image","id":"a","format":"png","bytes":20000000}"#,
                20_000_000,
                "is the most",
            ),
        ] {
            let (why, seq) = goes_on(&then_log(line, &vec![b'\n'; bytes])).await;
            assert!(why.contains(text), "{why}");
            assert_eq!(seq, None);
        }
        let view = format!(
            r#"{{"type":"view","root":{}{}}}"#,
            r#"{"type":"row","children":["#.repeat(200),
            "]}".repeat(200)
        );
        goes_on(&then_log(&view, b"")).await;
    }

    #[tokio::test]
    async fn a_frame_that_is_not_usable_still_has_a_number() {
        for line in [
            r#"{"type":"frame","seq":7,"format":"gif","width":1,"height":1,"bytes":4}"#,
            r#"{"type":"frame","seq":7,"bytes":4}"#,
            r#"{"type":"frame","seq":7,"format":"bgra","width":2,"height":1,"bytes":4}"#,
            r#"{"type":"frame","seq":7,"format":"jpeg","width":2,"height":1,"bytes":4}"#,
        ] {
            assert_eq!(goes_on(&then_log(line, b"abcd")).await.1, Some(7), "{line}");
        }
    }

    #[tokio::test]
    async fn bytes_nobody_asked_for_are_dropped() {
        let data = then_log(r#"{"type":"hologram","bytes":5}"#, b"\n\n\n\n\n");
        let mut data = data.as_slice();
        let (message, bytes) = read(&mut data).await.unwrap().unwrap();
        assert_eq!((message, bytes.len()), (FromProgram::Unknown, 0));
        assert!(read(&mut data).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn a_line_that_is_no_message_ends_it() {
        for bad in ["hello", "", "5", "[5]", "null", "{\"type\":", "{} {}"] {
            let data = then_log(bad, b"");
            let error = read(&mut data.as_slice()).await.unwrap_err();
            assert!(matches!(error, ReadError::NotAMessage { .. }), "{error}");
            assert!(!error.goes_on());
        }
        // How much to skip is not known.
        for bytes in ["-1", "\"4\"", "1.5", "4,\"bytes\":5"] {
            let data = then_log(
                &format!(r#"{{"type":"log","text":"","bytes":{bytes}}}"#),
                b"",
            );
            let error = read(&mut data.as_slice()).await.unwrap_err();
            assert!(!error.goes_on(), "{bytes}");
        }
    }
}
