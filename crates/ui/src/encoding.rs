//! Text encodings of opened files, so a file is saved back the way it was stored.
//!
//! Recognised: UTF-8 (with or without a byte order mark), UTF-16 with a byte order mark,
//! and, for anything else that is not binary, Windows-1252 (Latin-1 plus the characters
//! Windows puts in 0x80-0x9F). Every byte has its own character in Windows-1252, so a file
//! guessed wrongly still shows (garbled) and is saved back byte for byte if left unedited.

/// How an open file is stored on disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

impl Encoding {
    /// The encoding with this `label`.
    pub fn from_label(label: &str) -> Option<Self> {
        [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
            Encoding::Windows1252,
        ]
        .into_iter()
        .find(|e| e.label() == label)
    }

    /// The name shown in the status bar.
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 with BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Windows1252 => "Windows-1252",
        }
    }
}

/// The error for a file with zero bytes in it (and no UTF-16 byte order mark).
pub const BINARY: &str = "This is a binary file, so it can't be opened as text.";

/// How many leading bytes are checked for a zero byte.
const SNIFF: usize = 8 * 1024;

/// What Windows-1252 has at 0x80-0x9F. The five unused bytes map to the control
/// characters of the same number, as browsers do, so every byte survives a round trip.
const CP1252_HIGH: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

/// Reads file contents as text, working out the encoding.
pub fn decode(bytes: &[u8]) -> Result<(String, Encoding), String> {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8(rest.to_vec())
            .map(|t| (t, Encoding::Utf8Bom))
            .map_err(|_| "The file says it is UTF-8 but is not valid UTF-8.".to_string());
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        return utf16(rest, u16::from_le_bytes).map(|t| (t, Encoding::Utf16Le));
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        return utf16(rest, u16::from_be_bytes).map(|t| (t, Encoding::Utf16Be));
    }
    if bytes[..bytes.len().min(SNIFF)].contains(&0) {
        return Err(BINARY.into());
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => Ok((t.to_string(), Encoding::Utf8)),
        Err(_) => Ok((
            bytes.iter().map(|&b| cp1252_char(b)).collect(),
            Encoding::Windows1252,
        )),
    }
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Result<String, String> {
    if bytes.len() % 2 != 0 {
        return Err("The file says it is UTF-16 but has an odd number of bytes.".into());
    }
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|&c| unit(c)).collect();
    String::from_utf16(&units)
        .map_err(|_| "The file says it is UTF-16 but is not valid UTF-16.".into())
}

fn cp1252_char(b: u8) -> char {
    match b {
        0x80..=0x9F => CP1252_HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

/// Turns text back into the bytes of `enc`. Fails with the first character the encoding
/// cannot store (only Windows-1252 has such characters).
pub fn encode(text: &str, enc: Encoding) -> Result<Vec<u8>, char> {
    match enc {
        Encoding::Utf8 => Ok(text.as_bytes().to_vec()),
        Encoding::Utf8Bom => {
            let mut out = b"\xEF\xBB\xBF".to_vec();
            out.extend_from_slice(text.as_bytes());
            Ok(out)
        }
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let le = enc == Encoding::Utf16Le;
            let mut out = if le {
                vec![0xFF, 0xFE]
            } else {
                vec![0xFE, 0xFF]
            };
            for u in text.encode_utf16() {
                out.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
            }
            Ok(out)
        }
        Encoding::Windows1252 => text
            .chars()
            .map(|c| match c as u32 {
                0..=0x7F | 0xA0..=0xFF => Ok(c as u8),
                _ => CP1252_HIGH
                    .iter()
                    .position(|&h| h == c)
                    .map(|i| 0x80 + i as u8)
                    .ok_or(c),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn utf8_stays_utf8() {
        assert_eq!(
            decode("héllo".as_bytes()).unwrap(),
            ("héllo".into(), Encoding::Utf8)
        );
        assert_eq!(decode(b"").unwrap(), (String::new(), Encoding::Utf8));
        let (t, e) = decode(b"\xEF\xBB\xBFhi").unwrap();
        assert_eq!((t.as_str(), e), ("hi", Encoding::Utf8Bom));
        assert_eq!(encode("hi", Encoding::Utf8Bom).unwrap(), b"\xEF\xBB\xBFhi");
    }

    #[core::prelude::v1::test]
    fn latin1_files_open_and_save_back_unchanged() {
        // "café – 5€" in Windows-1252.
        let bytes = b"caf\xE9 \x96 5\x80";
        let (text, enc) = decode(bytes).unwrap();
        assert_eq!((text.as_str(), enc), ("café – 5€", Encoding::Windows1252));
        assert_eq!(encode(&text, enc).unwrap(), bytes);
        // Every non-zero byte round-trips, the five unused ones included.
        let all: Vec<u8> = (1..=255).collect();
        let (text, enc) = decode(&all).unwrap();
        assert_eq!(enc, Encoding::Windows1252);
        assert_eq!(encode(&text, enc).unwrap(), all);
    }

    #[core::prelude::v1::test]
    fn windows1252_refuses_what_it_cannot_store() {
        assert_eq!(encode("ok ✓", Encoding::Windows1252), Err('✓'));
        assert_eq!(encode("\u{0080}", Encoding::Windows1252), Err('\u{0080}'));
    }

    #[core::prelude::v1::test]
    fn utf16_with_a_byte_order_mark() {
        let le = encode("hé𝄞", Encoding::Utf16Le).unwrap();
        assert_eq!(&le[..4], &[0xFF, 0xFE, b'h', 0]);
        assert_eq!(decode(&le).unwrap(), ("hé𝄞".into(), Encoding::Utf16Le));
        let be = encode("hé𝄞", Encoding::Utf16Be).unwrap();
        assert_eq!(&be[..4], &[0xFE, 0xFF, 0, b'h']);
        assert_eq!(decode(&be).unwrap(), ("hé𝄞".into(), Encoding::Utf16Be));
        assert!(decode(b"\xFF\xFEa").is_err());
        // An unpaired surrogate.
        assert!(decode(b"\xFF\xFE\x00\xD8").is_err());
    }

    #[core::prelude::v1::test]
    fn zero_bytes_mean_binary() {
        assert_eq!(decode(b"\x7FELF\x02\x01\x00\x00").unwrap_err(), BINARY);
        let mut late = vec![b'a'; SNIFF];
        late.push(0);
        // Only the start is checked; a zero later on is kept as text.
        assert!(decode(&late).is_ok());
    }
}
