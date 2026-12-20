//! The LSP wire format: JSON-RPC messages, each preceded by a `Content-Length` header.
use serde_json::Value;
use std::io;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Largest message accepted (a server sending more is broken or hostile).
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// Reads one message. `Ok(None)` at a clean end of the stream.
pub async fn read_message<R: AsyncBufRead + Unpin>(r: &mut R) -> io::Result<Option<Value>> {
    let mut length: Option<usize> = None;
    let mut headers = false;
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line).await? == 0 {
            return if !headers {
                Ok(None)
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        }
        let l = line.trim_end();
        if l.is_empty() {
            if headers {
                break;
            }
            continue;
        }
        headers = true;
        if let Some((name, value)) = l.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().ok();
            }
        }
    }
    let len = length
        .filter(|n| *n <= MAX_MESSAGE)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad Content-Length"))?;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    serde_json::from_slice(&buf)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Writes one message.
pub async fn write_message<W: AsyncWrite + Unpin>(w: &mut W, msg: &Value) -> io::Result<()> {
    let body = msg.to_string();
    let head = format!("Content-Length: {}\r\n\r\n", body.len());
    w.write_all(head.as_bytes()).await?;
    w.write_all(body.as_bytes()).await?;
    w.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn round_trips_messages() {
        let mut buf: Vec<u8> = Vec::new();
        write_message(&mut buf, &json!({"id": 1, "x": "é"}))
            .await
            .unwrap();
        write_message(&mut buf, &json!({"id": 2})).await.unwrap();
        let mut r = tokio::io::BufReader::new(&buf[..]);
        assert_eq!(
            read_message(&mut r).await.unwrap(),
            Some(json!({"id": 1, "x": "é"}))
        );
        assert_eq!(read_message(&mut r).await.unwrap(), Some(json!({"id": 2})));
        assert_eq!(read_message(&mut r).await.unwrap(), None);
    }

    #[tokio::test]
    async fn accepts_extra_headers_and_rejects_bad_lengths() {
        let raw = b"Content-Type: x\r\ncontent-length: 2\r\n\r\n{}";
        let mut r = tokio::io::BufReader::new(&raw[..]);
        assert_eq!(read_message(&mut r).await.unwrap(), Some(json!({})));
        let raw = b"Content-Length: nope\r\n\r\n{}";
        let mut r = tokio::io::BufReader::new(&raw[..]);
        assert!(read_message(&mut r).await.is_err());
        let raw = b"Content-Length: 10\r\n\r\n{}";
        let mut r = tokio::io::BufReader::new(&raw[..]);
        assert!(read_message(&mut r).await.is_err());
    }
}
