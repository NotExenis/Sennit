//! Broken, huge, endless and random input: no panic, and no more memory than the input is worth.
//! One test, as it measures the memory of the whole process.
use panes::io::{read, ReadError, MAX_LINE};
use panes::{limits, manifest, saved, Format, Manifest};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use tokio::io::{AsyncReadExt, BufReader};

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

// SAFETY: passes everything on to the system's allocator. `realloc` is the default, which calls
// these.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), Relaxed) + layout.size();
        MOST.fetch_max(now, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const MB: usize = 1024 * 1024;

/// How much more memory than before was in use at the worst moment, in MB.
async fn most<T>(work: impl std::future::Future<Output = T>) -> (T, usize) {
    let before = NOW.load(Relaxed);
    MOST.store(before, Relaxed);
    let out = work.await;
    (out, MOST.load(Relaxed).saturating_sub(before) / MB)
}

/// Random numbers that are the same in every run.
struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

#[tokio::test]
async fn hostile_input_neither_panics_nor_fills_the_memory() {
    announced_but_not_sent().await;
    endless().await;
    skipped_bytes_are_not_kept().await;
    full_lines().await;
    random().await;
}

async fn announced_but_not_sent() {
    let line = b"{\"type\":\"frame\",\"seq\":1,\"format\":\"bgra\",\"width\":4096,\"height\":4096,\"bytes\":67108864}\nabc";
    let (result, mb) = most(read(&mut line.as_slice())).await;
    assert!(matches!(result, Err(ReadError::Io(_))));
    assert!(mb < 1, "{mb} MB");
}

async fn endless() {
    for byte in [b'x', b'{', b'[', b' ', b'"', 0, 0xff] {
        let mut from = BufReader::new(tokio::io::repeat(byte));
        let (result, mb) = most(read(&mut from)).await;
        assert!(matches!(result, Err(ReadError::LongLine)));
        assert!(mb <= 4, "{mb} MB");
    }
}

async fn skipped_bytes_are_not_kept() {
    let line = &b"{\"type\":\"log\",\"text\":\"\",\"bytes\":67108864}\n"[..];
    let mut from = BufReader::new(line.chain(tokio::io::repeat(b'x')));
    let (result, mb) = most(read(&mut from)).await;
    assert!(result.unwrap().unwrap().1.is_empty());
    assert!(mb < 1, "{mb} MB");
}

/// Lines of nearly 1 MB, made to take as much room or as many steps as possible.
async fn full_lines() {
    let fill = |start: &str, part: &str, end: &str| {
        let n = (MAX_LINE - 1 - start.len() - end.len()) / part.len();
        format!("{start}{}{end}\n", part.repeat(n))
    };
    for line in [
        fill("{\"type\":\"view\",\"root\":{\"type\":\"column\",\"children\":[", "{\"type\":\"divider\"},", "{\"type\":\"divider\"}]}}"),
        fill("{\"type\":\"view\",\"root\":{\"type\":\"table\",\"id\":\"t\",\"columns\":[],\"rows\":[", "[],", "[]]}}"),
        fill("{\"type\":\"view\",\"root\":{\"type\":\"table\",\"id\":\"t\",\"columns\":[],\"rows\":[[", "\"\",", "\"\"]]}}"),
        fill("{\"type\":\"log\",\"x\":[", "0,", "0]}"),
        fill("{\"type\":\"log\",\"text\":\"", "\\n", "\"}"),
        fill("{\"type\":\"view\",\"root\":", "[", ""),
        fill("{\"type\":\"view\",\"root\":", "{\"type\":\"row\",\"children\":[", ""),
        fill("{\"a\":", "{\"a\":", ""),
    ] {
        let started = std::time::Instant::now();
        let (_, mb) = most(read(&mut line.as_bytes())).await;
        assert!(mb <= 64, "{mb} MB for {}", &line[..60]);
        assert!(started.elapsed().as_secs() < 10, "{}", &line[..60]);
    }
}

async fn random() {
    let mut random = Random(0x5eed);
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x09\0\0\0\x09\x08\x06\0\0\0";
    let jpeg = b"\xff\xd8\xff\xe0\0\x04ab\xff\xc0\0\x0b\x08\0\x09\0\x09\x01\x01\x11\0";
    let messages: Vec<Vec<u8>> = vec![
        b"{\"type\":\"view\",\"root\":{\"type\":\"column\",\"children\":[{\"type\":\"slider\",\"id\":\"s\",\"min\":0,\"max\":10,\"step\":1,\"value\":3},{\"type\":\"table\",\"id\":\"t\",\"columns\":[\"a\"],\"rows\":[[\"1\"]]}]}}\n".to_vec(),
        [&b"{\"type\":\"image\",\"id\":\"a\",\"format\":\"png\",\"bytes\":29}\n"[..], png].concat(),
        [&b"{\"type\":\"image\",\"id\":\"a\",\"format\":\"jpeg\",\"bytes\":23}\n"[..], jpeg].concat(),
        b"{\"type\":\"frame\",\"seq\":1,\"format\":\"bgra\",\"width\":1,\"height\":1,\"bytes\":4}\nabcd".to_vec(),
        b"{\"type\":\"ready\",\"protocol\":1,\"tools\":true}\n".to_vec(),
    ];
    let texts = [
        &b"name = \"a\"\ntitle = \"b\"\n[command]\nwindows = [\"a.exe\", \"./b\"]\nlinux = [\"./a\"]\nmacos = [\"a\"]"[..],
        b"[{\"name\":\"a\",\"title\":\"b\",\"source\":{\"folder\":\"c\"},\"on\":true,\"approved\":[\"d\"]}]",
    ];
    let change = |random: &mut Random, data: &mut Vec<u8>| {
        for _ in 0..random.below(4) {
            let at = random.below(data.len());
            match random.below(4) {
                0 => data[at] = random.below(256) as u8,
                1 => data[at] = b"{}[]\",:0195.-\n\\"[random.below(15)],
                2 => data.truncate(at + 1),
                _ => data.insert(at, random.below(256) as u8),
            }
        }
    };
    let ((mut whole, mut lost), mb) = most(async {
        let (mut whole, mut lost) = (0, 0);
        for _ in 0..40_000 {
            let mut data = Vec::new();
            for _ in 0..3 {
                data.extend(&messages[random.below(messages.len())]);
            }
            change(&mut random, &mut data);
            let mut from = data.as_slice();
            loop {
                match read(&mut from).await {
                    Ok(Some((message, bytes))) => {
                        assert!(limits::check(&message, bytes.len()).is_ok());
                        whole += 1;
                    }
                    Ok(None) => break,
                    Err(e) if e.goes_on() => lost += 1,
                    Err(_) => break,
                }
            }

            let mut noise: Vec<u8> = (0..random.below(200))
                .map(|_| random.below(256) as u8)
                .collect();
            let _ = read(&mut noise.as_slice()).await;
            let _ = limits::picture_size(Format::Png, &noise);
            noise.splice(0..0, *b"\xff\xd8\xff");
            let _ = limits::picture_size(Format::Jpeg, &noise);

            let mut text = texts[random.below(2)].to_vec();
            change(&mut random, &mut text);
            let text = String::from_utf8_lossy(&text);
            let _ = saved::read(&text);
            if let Ok(manifest) = Manifest::parse(&text) {
                assert!(manifest::check_name(&manifest.name).is_ok());
                let _ = manifest.command(&std::env::temp_dir());
            }
        }
        (whole, lost)
    })
    .await;
    // Otherwise this tested little.
    whole /= 1000;
    lost /= 1000;
    assert!(whole > 10 && lost > 1, "{whole}000 whole, {lost}000 lost");
    assert!(mb <= 4, "{mb} MB");
}
