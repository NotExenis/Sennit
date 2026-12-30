//! What a message may hold. [`crate::io::read`] applies all of this except [`room_for`], so what
//! it returns can be drawn. The texts are for the author of the program.
use crate::messages::{Format, FromProgram, TextStyle, Widget};
use std::collections::HashSet;

pub const MAX_WIDGETS: usize = 2000;
/// Widgets inside each other, the outermost included.
pub const MAX_DEPTH: usize = 16;
/// Lines and bytes of all Markdown in a view together. All of it is laid out on every redraw.
pub const MAX_MARKDOWN_LINES: usize = 1000;
pub const MAX_MARKDOWN: usize = 100_000;
/// Lists and quotes inside each other in Markdown.
pub const MAX_MARKDOWN_DEPTH: usize = 50;
/// Rows in a table.
pub const MAX_ROWS: usize = 5000;
/// Bytes in an id.
pub const MAX_ID: usize = 200;
/// The longer side of a picture, in pixels.
pub const MAX_SIDE: u32 = 4096;
/// The bytes of a PNG or JPEG.
pub const MAX_ENCODED: usize = 16 * 1024 * 1024;
/// The memory for all pictures of a program together, decoded.
pub const MAX_PICTURES: usize = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Refused {
    #[error("The view has more than {MAX_WIDGETS} widgets.")]
    TooManyWidgets,
    #[error("The widgets are nested more than {MAX_DEPTH} deep.")]
    TooDeep,
    #[error(
        "The Markdown of a view has more than {MAX_MARKDOWN_LINES} lines or {MAX_MARKDOWN} bytes."
    )]
    TooMuchMarkdown,
    #[error("The Markdown has lists or quotes nested more than {MAX_MARKDOWN_DEPTH} deep.")]
    DeepMarkdown,
    #[error("An id is empty.")]
    EmptyId,
    #[error("An id is longer than {MAX_ID} bytes.")]
    LongId,
    #[error("The id '{0}' is used twice.")]
    SameId(String),
    #[error("The table '{id}' has {rows} rows; {MAX_ROWS} is the most.")]
    TooManyRows { id: String, rows: usize },
    #[error("The slider '{0}' needs a min below its max and a step above 0.")]
    Slider(String),
    #[error("An image has to be PNG or JPEG. Raw pixels are for a frame.")]
    RawImage,
    #[error("The picture has {0} bytes; {MAX_ENCODED} is the most for PNG and JPEG.")]
    TooManyBytes(usize),
    #[error("The picture is {0} x {1} pixels; each side has to be from 1 to {MAX_SIDE}.")]
    Size(u32, u32),
    #[error("A raw frame of {width} x {height} has {needed} bytes, not {got}.")]
    RawBytes {
        width: u32,
        height: u32,
        needed: usize,
        got: usize,
    },
    #[error("The bytes are not a {0} picture.")]
    NotAPicture(&'static str),
    #[error("The frame says {said:?} pixels, but its picture has {is:?}.")]
    OtherSize { said: (u32, u32), is: (u32, u32) },
    #[error("All pictures together need more than 256 MB.")]
    PicturesFull,
}

/// Checks a message before the bytes that follow it are read. `count`: how many there are.
pub fn check(message: &FromProgram, count: usize) -> Result<(), Refused> {
    match message {
        FromProgram::View { root } => check_view(root),
        FromProgram::Image { id, format } => {
            check_id(id)?;
            if raw(*format) {
                return Err(Refused::RawImage);
            }
            check_encoded(count)
        }
        FromProgram::Frame {
            format,
            width,
            height,
            ..
        } => {
            check_size(*width, *height)?;
            if !raw(*format) {
                return check_encoded(count);
            }
            let needed = decoded(*width, *height);
            if count == needed {
                Ok(())
            } else {
                Err(Refused::RawBytes {
                    width: *width,
                    height: *height,
                    needed,
                    got: count,
                })
            }
        }
        _ => Ok(()),
    }
}

/// Checks the picture that came with a message, by its header.
pub fn check_bytes(message: &FromProgram, bytes: &[u8]) -> Result<(), Refused> {
    match message {
        FromProgram::Image { format, .. } => {
            let (width, height) = picture_size(*format, bytes)?;
            check_size(width, height)
        }
        FromProgram::Frame {
            format,
            width,
            height,
            ..
        } if !raw(*format) => {
            let (said, is) = ((*width, *height), picture_size(*format, bytes)?);
            if said == is {
                Ok(())
            } else {
                Err(Refused::OtherSize { said, is })
            }
        }
        _ => Ok(()),
    }
}

/// Checks the widgets of a view.
pub fn check_view(root: &Widget) -> Result<(), Refused> {
    fn walk<'a>(
        w: &'a Widget,
        depth: usize,
        count: &mut usize,
        ids: &mut HashSet<&'a str>,
        markdown: &mut (usize, usize),
    ) -> Result<(), Refused> {
        *count += 1;
        if *count > MAX_WIDGETS {
            return Err(Refused::TooManyWidgets);
        }
        if depth > MAX_DEPTH {
            return Err(Refused::TooDeep);
        }
        let id = match w {
            Widget::Column { children }
            | Widget::Row { children }
            | Widget::Scroll { children } => {
                return children
                    .iter()
                    .try_for_each(|c| walk(c, depth + 1, count, ids, markdown));
            }
            Widget::Text {
                text,
                style: TextStyle::Markdown,
            } => {
                markdown.0 += text.lines().count();
                markdown.1 += text.len();
                if markdown.0 > MAX_MARKDOWN_LINES || markdown.1 > MAX_MARKDOWN {
                    return Err(Refused::TooMuchMarkdown);
                }
                if text.lines().any(|l| nesting(l) > MAX_MARKDOWN_DEPTH) {
                    return Err(Refused::DeepMarkdown);
                }
                return Ok(());
            }
            Widget::Text { .. } | Widget::Progress { .. } | Widget::Divider | Widget::Unknown => {
                return Ok(())
            }
            Widget::Button { id, .. }
            | Widget::Checkbox { id, .. }
            | Widget::Input { id, .. }
            | Widget::Slider { id, .. }
            | Widget::Select { id, .. }
            | Widget::Table { id, .. }
            | Widget::Image { id, .. } => id,
        };
        check_id(id)?;
        if !ids.insert(id) {
            return Err(Refused::SameId(id.clone()));
        }
        match w {
            Widget::Table { rows, .. } if rows.len() > MAX_ROWS => Err(Refused::TooManyRows {
                id: id.clone(),
                rows: rows.len(),
            }),
            Widget::Slider { min, max, step, .. }
                if !(min < max && (max - min).is_finite() && *step > 0.) =>
            {
                Err(Refused::Slider(id.clone()))
            }
            _ => Ok(()),
        }
    }
    walk(root, 1, &mut 0, &mut HashSet::new(), &mut (0, 0))
}

/// How deep the start of a line of Markdown is nested at most: its quote and list signs, and two
/// spaces for each list around it.
fn nesting(line: &str) -> usize {
    let (mut signs, mut spaces) = (0, 0);
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            ' ' => spaces += 1,
            '\t' => spaces += 4,
            '>' => signs += 1,
            '-' | '*' | '+' | '.' | ')' if rest.is_empty() || rest.starts_with([' ', '\t']) => {
                signs += 1
            }
            '0'..='9' => {}
            _ => break,
        }
    }
    signs + spaces / 2
}

/// The width and height in the header of a PNG or JPEG. Nothing is decoded.
pub fn picture_size(format: Format, bytes: &[u8]) -> Result<(u32, u32), Refused> {
    match format {
        Format::Png => png_size(bytes).ok_or(Refused::NotAPicture("PNG")),
        Format::Jpeg => jpeg_size(bytes).ok_or(Refused::NotAPicture("JPEG")),
        Format::Bgra | Format::Rgba => Err(Refused::RawImage),
    }
}

/// The bytes of a decoded picture.
pub fn decoded(width: u32, height: u32) -> usize {
    (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4)
}

/// Whether one more picture fits. `others`: the sizes of the pictures that stay, so without the
/// one it replaces. Each counts for at least 4 KB, or tiny ones could go on without end.
pub fn room_for(
    others: impl IntoIterator<Item = (u32, u32)>,
    width: u32,
    height: u32,
) -> Result<(), Refused> {
    let used = others
        .into_iter()
        .chain([(width, height)])
        .map(|(w, h)| decoded(w, h).max(4096))
        .fold(0, usize::saturating_add);
    if used > MAX_PICTURES {
        Err(Refused::PicturesFull)
    } else {
        Ok(())
    }
}

fn raw(format: Format) -> bool {
    matches!(format, Format::Bgra | Format::Rgba)
}

fn check_id(id: &str) -> Result<(), Refused> {
    match id.len() {
        0 => Err(Refused::EmptyId),
        n if n > MAX_ID => Err(Refused::LongId),
        _ => Ok(()),
    }
}

fn check_encoded(count: usize) -> Result<(), Refused> {
    if count > MAX_ENCODED {
        Err(Refused::TooManyBytes(count))
    } else {
        Ok(())
    }
}

fn check_size(width: u32, height: u32) -> Result<(), Refused> {
    let ok = 1..=MAX_SIDE;
    if ok.contains(&width) && ok.contains(&height) {
        Ok(())
    } else {
        Err(Refused::Size(width, height))
    }
}

/// The first chunk is always `IHDR`, which starts with the size.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let header = bytes
        .strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR")?
        .first_chunk::<8>()?;
    let [a, b, c, d, e, f, g, h] = *header;
    Some((
        u32::from_be_bytes([a, b, c, d]),
        u32::from_be_bytes([e, f, g, h]),
    ))
}

/// Goes from segment to segment up to the one that starts the picture.
fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut rest = bytes.strip_prefix(b"\xff\xd8")?;
    loop {
        rest = rest.strip_prefix(b"\xff")?;
        let (&kind, after) = rest.split_first()?;
        match kind {
            // Padding: the next byte is the marker.
            0xff => continue,
            // Markers without content.
            0x01 | 0xd0..=0xd7 => {
                rest = after;
                continue;
            }
            // The image data or the end, before any size.
            0x00 | 0xd8..=0xda => return None,
            _ => {}
        }
        let length = u16::from_be_bytes(*after.first_chunk()?) as usize;
        let segment = after.get(2..length)?;
        // The frame headers, without the tables that sit between their numbers.
        if matches!(kind, 0xc0..=0xcf) && !matches!(kind, 0xc4 | 0xc8 | 0xcc) {
            let [_, h1, h2, w1, w2] = *segment.first_chunk()?;
            return Some((
                u16::from_be_bytes([w1, w2]).into(),
                u16::from_be_bytes([h1, h2]).into(),
            ));
        }
        rest = after.get(length..)?;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        out.extend(width.to_be_bytes());
        out.extend(height.to_be_bytes());
        out.extend([8, 6, 0, 0, 0]);
        out
    }

    pub(crate) fn jpeg(width: u16, height: u16) -> Vec<u8> {
        // A comment that holds something like a size, a table, then the real one after padding.
        let mut out = b"\xff\xd8\xff\xfe\0\x09\xff\xc0\0\x11\x08\0\x01".to_vec();
        out.extend(b"\xff\xc4\0\x04ab\xff\xff\xc2\0\x0b\x08");
        out.extend(height.to_be_bytes());
        out.extend(width.to_be_bytes());
        out.extend([1, 1, 0x11, 0]);
        out
    }

    fn button(id: &str) -> Widget {
        Widget::Button {
            id: id.into(),
            label: String::new(),
            disabled: false,
        }
    }

    fn column(children: Vec<Widget>) -> Widget {
        Widget::Column { children }
    }

    #[test]
    fn counts_widgets() {
        let with = |n| column(vec![Widget::Divider; n]);
        assert_eq!(check_view(&with(MAX_WIDGETS - 1)), Ok(()));
        assert_eq!(check_view(&with(MAX_WIDGETS)), Err(Refused::TooManyWidgets));
    }

    #[test]
    fn measures_depth() {
        let deep = |n| (1..n).fold(Widget::Divider, |w, _| column(vec![w]));
        let markdown = |text: String| {
            check_view(&Widget::Text {
                text,
                style: TextStyle::Markdown,
            })
        };
        assert_eq!(markdown("- a\n".repeat(MAX_MARKDOWN_LINES)), Ok(()));
        assert_eq!(
            markdown("a\n".repeat(MAX_MARKDOWN_LINES + 1)),
            Err(Refused::TooMuchMarkdown)
        );
        assert_eq!(
            markdown("a".repeat(MAX_MARKDOWN + 1)),
            Err(Refused::TooMuchMarkdown)
        );
        for sign in [">", "> ", "- ", "1. ", "    "] {
            let text = |n: usize| format!("x\n{}a", sign.repeat(n));
            assert_eq!(markdown(text(20)), Ok(()), "{sign}");
            assert_eq!(markdown(text(60)), Err(Refused::DeepMarkdown), "{sign}");
        }
        assert_eq!(markdown("-".repeat(200)), Ok(()));
        assert_eq!(check_view(&deep(MAX_DEPTH)), Ok(()));
        assert_eq!(check_view(&deep(MAX_DEPTH + 1)), Err(Refused::TooDeep));
    }

    #[test]
    fn ids_are_unique_whatever_the_widget() {
        let image = Widget::Image {
            id: "a".into(),
            hover: false,
        };
        assert_eq!(
            check_view(&column(vec![button("a"), column(vec![image])])),
            Err(Refused::SameId("a".into()))
        );
        assert_eq!(check_view(&button("")), Err(Refused::EmptyId));
        assert_eq!(
            check_view(&button(&"a".repeat(MAX_ID + 1))),
            Err(Refused::LongId)
        );
        assert_eq!(check_view(&column(vec![button("a"), button("A")])), Ok(()));
    }

    #[test]
    fn counts_rows() {
        let table = |n| Widget::Table {
            id: "t".into(),
            columns: vec![],
            rows: vec![vec![]; n],
        };
        assert_eq!(check_view(&table(MAX_ROWS)), Ok(()));
        assert_eq!(
            check_view(&table(MAX_ROWS + 1)).unwrap_err().to_string(),
            "The table 't' has 5001 rows; 5000 is the most."
        );
    }

    #[test]
    fn a_slider_needs_a_range() {
        let slider = |min, max, step| {
            check_view(&Widget::Slider {
                id: "s".into(),
                min,
                max,
                step,
                value: 0.,
            })
            .is_ok()
        };
        assert!(slider(0., 1., 0.1));
        assert!(!slider(1., 1., 0.1));
        assert!(!slider(2., 1., 0.1));
        assert!(!slider(0., 1., 0.));
        assert!(!slider(f64::MIN, f64::MAX, 1.));
        assert!(!slider(f64::NAN, 1., 1.));
    }

    #[test]
    fn reads_sizes_from_headers() {
        assert_eq!(picture_size(Format::Png, &png(640, 480)), Ok((640, 480)));
        assert_eq!(picture_size(Format::Jpeg, &jpeg(640, 480)), Ok((640, 480)));
        assert_eq!(
            picture_size(Format::Jpeg, &png(640, 480)),
            Err(Refused::NotAPicture("JPEG"))
        );
    }

    #[test]
    fn cut_off_headers_are_no_picture() {
        for (format, whole, needed) in [
            (Format::Png, png(9, 9), 24),
            // Without the last 4 bytes the segment is shorter than it says.
            (Format::Jpeg, jpeg(9, 9), jpeg(9, 9).len()),
        ] {
            for n in 0..needed {
                assert!(picture_size(format, &whole[..n]).is_err(), "{format:?} {n}");
            }
            assert!(picture_size(format, &whole[..needed]).is_ok());
        }
        // Lengths that lead nowhere.
        for bad in [&b"\xff\xd8\xff\xe0\0\0"[..], b"\xff\xd8\xff\xe0\0\x01\xff"] {
            assert!(picture_size(Format::Jpeg, bad).is_err());
        }
    }

    #[test]
    fn a_picture_has_a_largest_size() {
        let image = |format| FromProgram::Image {
            id: "a".into(),
            format,
        };
        let m = image(Format::Png);
        assert_eq!(check(&m, MAX_ENCODED), Ok(()));
        assert!(check(&m, MAX_ENCODED + 1).is_err());
        assert_eq!(check(&image(Format::Rgba), 4), Err(Refused::RawImage));
        assert_eq!(check_bytes(&m, &png(4096, 1)), Ok(()));
        for (w, h) in [(4097, 1), (1, 4097), (0, 1), (1, 0), (u32::MAX, u32::MAX)] {
            assert_eq!(check_bytes(&m, &png(w, h)), Err(Refused::Size(w, h)));
        }
    }

    #[test]
    fn a_frame_is_as_large_as_it_says() {
        let frame = |format, width, height| FromProgram::Frame {
            seq: 1,
            format,
            width,
            height,
        };
        assert_eq!(check(&frame(Format::Bgra, 3, 2), 24), Ok(()));
        assert_eq!(
            check(&frame(Format::Bgra, 3, 2), 23)
                .unwrap_err()
                .to_string(),
            "A raw frame of 3 x 2 has 24 bytes, not 23."
        );
        assert_eq!(
            check(&frame(Format::Rgba, 4096, 4096), crate::io::MAX_BYTES),
            Ok(())
        );
        assert!(check(&frame(Format::Rgba, u32::MAX, u32::MAX), 0).is_err());
        assert!(check(&frame(Format::Rgba, 0, 0), 0).is_err());
        assert_eq!(check_bytes(&frame(Format::Png, 3, 2), &png(3, 2)), Ok(()));
        assert_eq!(
            check_bytes(&frame(Format::Png, 3, 2), &png(30, 2)),
            Err(Refused::OtherSize {
                said: (3, 2),
                is: (30, 2)
            })
        );
    }

    #[test]
    fn all_pictures_share_one_limit() {
        assert_eq!(room_for([(4096, 4096); 3], 4096, 4096), Ok(()));
        assert_eq!(
            room_for([(4096, 4096); 4], 1, 1),
            Err(Refused::PicturesFull)
        );
        assert_eq!(
            room_for(vec![(1, 1); MAX_PICTURES / 4096], 1, 1),
            Err(Refused::PicturesFull)
        );
    }
}
