//! A terminal session: a shell in a real PTY plus a VT emulator. No UI code.
//!
//! The reader thread feeds the PTY output into a `vt100` parser; the UI asks for a
//! [`Snapshot`] of the visible screen and writes keystrokes back with [`Terminal::write`].
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::io::{self, Read, Write};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

const SCROLLBACK_LINES: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl From<vt100::Color> for Color {
    fn from(c: vt100::Color) -> Self {
        match c {
            vt100::Color::Default => Color::Default,
            vt100::Color::Idx(i) => Color::Indexed(i),
            vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            fg: Color::Default,
            bg: Color::Default,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            inverse: false,
        }
    }
}

/// One screen cell. A wide character occupies two cells: the first holds the text and
/// has `wide` set, the second is a continuation with empty `text`.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub text: String,
    pub wide: bool,
    pub continuation: bool,
    pub style: Style,
}

/// The visible screen at one moment.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub rows: Vec<Vec<Cell>>,
    /// Cursor (row, column), 0-based, within the visible screen.
    pub cursor: (u16, u16),
    pub cursor_visible: bool,
    /// How many lines the view is scrolled back (0 = live).
    pub scrolled: usize,
    /// Lines available above the live screen.
    pub history: usize,
}

impl Snapshot {
    /// Text between two cells (inclusive, either order), one `\n` per row, trailing blanks trimmed.
    pub fn text_between(&self, a: (u16, u16), b: (u16, u16)) -> String {
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        let mut out = String::new();
        for r in start.0..=end.0 {
            let Some(row) = self.rows.get(r as usize) else {
                break;
            };
            let from = if r == start.0 { start.1 as usize } else { 0 };
            let to = if r == end.0 {
                (end.1 as usize + 1).min(row.len())
            } else {
                row.len()
            };
            let mut line = String::new();
            for cell in row.iter().take(to).skip(from) {
                if cell.continuation {
                    continue;
                }
                if cell.text.is_empty() {
                    line.push(' ');
                } else {
                    line.push_str(&cell.text);
                }
            }
            out.push_str(line.trim_end());
            if r != end.0 {
                out.push('\n');
            }
        }
        out
    }
}

/// Which mouse events the running program wants to receive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MouseMode {
    /// The program does not use the mouse (the terminal selects text instead).
    #[default]
    Off,
    /// Button presses only.
    Press,
    /// Presses and releases.
    PressRelease,
    /// Presses, releases and movement while a button is held.
    ButtonMotion,
    /// Everything, including movement without a button.
    AnyMotion,
}

/// Input-affecting modes the running program has switched on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modes {
    pub application_cursor: bool,
    pub bracketed_paste: bool,
    pub alternate_screen: bool,
    pub mouse: MouseMode,
    /// Mouse reports use the SGR encoding (`CSI < ... M/m`); otherwise the classic byte encoding.
    pub mouse_sgr: bool,
    /// Mouse reports use the UTF-8 byte encoding (classic encoding with larger coordinates).
    pub mouse_utf8: bool,
}

pub struct SpawnOptions {
    pub rows: u16,
    pub cols: u16,
    pub cwd: Option<PathBuf>,
    /// Program and arguments; `None` starts `$SHELL` (or `/bin/sh`).
    pub command: Option<Vec<String>>,
    /// Lines of history to keep; `None` uses the default (5000).
    pub scrollback: Option<usize>,
    /// Extra environment variables for the program.
    pub env: Vec<(String, std::ffi::OsString)>,
}

/// Bytes for the program. A dedicated thread writes them, so a program that is not reading
/// its input never blocks the caller (the UI thread, or the reader thread answering queries).
type InputSender = std::sync::mpsc::Sender<Vec<u8>>;

/// Answers the terminal queries programs expect a real terminal to answer
/// (without these, shells such as fish stall at startup waiting for a reply).
struct Replies {
    input: InputSender,
}

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        let reply: Option<String> = match (i1, c) {
            // Device status report.
            (None, 'n') if first == 5 => Some("\x1b[0n".into()),
            (None, 'n') if first == 6 => {
                let (r, col) = screen.cursor_position();
                Some(format!("\x1b[{};{}R", r + 1, col + 1))
            }
            // Primary / secondary device attributes.
            (None, 'c') if first == 0 => Some("\x1b[?62;22c".into()),
            (Some(b'>'), 'c') => Some("\x1b[>0;0;0c".into()),
            _ => None,
        };
        if let Some(reply) = reply {
            let _ = self.input.send(reply.into_bytes());
        }
    }
}

/// The user's shell: `$SHELL` (or `/bin/sh`) on Unix, PowerShell on Windows.
fn default_shell() -> Vec<String> {
    if cfg!(windows) {
        vec!["powershell.exe".into(), "-NoLogo".into()]
    } else {
        vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())]
    }
}

pub struct Terminal {
    parser: Arc<Mutex<vt100::Parser<Replies>>>,
    input: InputSender,
    master: Mutex<Box<dyn MasterPty + Send>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    exited: Arc<AtomicBool>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v.max(1)).unwrap_or(NonZeroU16::MIN)
}

impl Terminal {
    /// Starts the program in a new PTY. `on_update` is called from the reader thread
    /// whenever the screen may have changed (and once when the program exits).
    pub fn spawn(opts: SpawnOptions, on_update: impl Fn() + Send + 'static) -> io::Result<Self> {
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows: opts.rows.max(1),
                cols: opts.cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(io::Error::other)?;

        let argv = opts.command.unwrap_or_else(default_shell);
        let mut cmd = CommandBuilder::new(&argv[0]);
        cmd.args(&argv[1..]);
        if let Some(cwd) = &opts.cwd {
            cmd.cwd(cwd);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "sennit");
        for (k, v) in &opts.env {
            cmd.env(k, v);
        }
        let child = pair.slave.spawn_command(cmd).map_err(io::Error::other)?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let mut writer = pair.master.take_writer().map_err(io::Error::other)?;
        let (input, queued) = std::sync::mpsc::channel::<Vec<u8>>();
        // Ends when the terminal (and with it every sender) is dropped, or the program is gone.
        std::thread::Builder::new()
            .name("terminal-writer".into())
            .spawn(move || {
                for bytes in queued {
                    if writer
                        .write_all(&bytes)
                        .and_then(|()| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        let parser = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(
            nz(opts.rows),
            nz(opts.cols),
            opts.scrollback.unwrap_or(SCROLLBACK_LINES),
            Replies {
                input: input.clone(),
            },
        )));
        let exited = Arc::new(AtomicBool::new(false));

        {
            let parser = parser.clone();
            let exited = exited.clone();
            std::thread::Builder::new()
                .name("terminal-reader".into())
                .spawn(move || {
                    let mut buf = [0u8; 16 * 1024];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                lock(&parser).process(&buf[..n]);
                                on_update();
                            }
                        }
                    }
                    exited.store(true, Ordering::SeqCst);
                    on_update();
                })?;
        }

        Ok(Terminal {
            parser,
            input,
            master: Mutex::new(pair.master),
            child: Mutex::new(child),
            exited,
        })
    }

    /// Sends bytes (keystrokes, pasted text) to the program. Never blocks: the bytes are
    /// queued and written in order by the writer thread.
    pub fn write(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            let _ = self.input.send(bytes.to_vec());
        }
    }

    pub fn resize(&self, rows: u16, cols: u16) {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let _ = lock(&self.master).resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        lock(&self.parser).set_size(nz(rows), nz(cols));
    }

    pub fn exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }

    pub fn modes(&self) -> Modes {
        let p = lock(&self.parser);
        let s = p.screen();
        Modes {
            application_cursor: s.application_cursor(),
            bracketed_paste: s.bracketed_paste(),
            alternate_screen: s.alternate_screen(),
            mouse: match s.mouse_protocol_mode() {
                vt100::MouseProtocolMode::None => MouseMode::Off,
                vt100::MouseProtocolMode::Press => MouseMode::Press,
                vt100::MouseProtocolMode::PressRelease => MouseMode::PressRelease,
                vt100::MouseProtocolMode::ButtonMotion => MouseMode::ButtonMotion,
                vt100::MouseProtocolMode::AnyMotion => MouseMode::AnyMotion,
            },
            mouse_sgr: s.mouse_protocol_encoding() == vt100::MouseProtocolEncoding::Sgr,
            mouse_utf8: s.mouse_protocol_encoding() == vt100::MouseProtocolEncoding::Utf8,
        }
    }

    /// Number of lines of history above the live screen.
    pub fn history_len(&self) -> usize {
        lock(&self.parser).screen().scrollback_len()
    }

    /// Scrolls to an absolute position: `0` is the live screen, larger is further back.
    /// Returns the resulting offset.
    pub fn scroll_to(&self, offset: usize) -> usize {
        let mut p = lock(&self.parser);
        p.screen_mut().set_scrollback(offset);
        p.screen().scrollback()
    }

    /// All text lines, oldest first: the scrollback followed by the visible screen
    /// (trailing spaces trimmed). The view position is left as it was.
    pub fn history_lines(&self) -> Vec<String> {
        let mut p = lock(&self.parser);
        let saved = p.screen().scrollback();
        let (rows, cols) = {
            let (r, c) = p.screen().size();
            (r.get() as usize, c.get())
        };
        p.screen_mut().set_scrollback(usize::MAX);
        let n = p.screen().scrollback();
        let total = n + rows;
        let mut lines = vec![String::new(); total];
        // The window at offset `k` shows lines `n - k .. n - k + rows`.
        let mut k = n;
        loop {
            p.screen_mut().set_scrollback(k);
            for (r, text) in p.screen().rows(0, cols).enumerate() {
                let idx = n - k + r;
                if idx < total {
                    lines[idx] = text.trim_end().to_string();
                }
            }
            if k == 0 {
                break;
            }
            k = k.saturating_sub(rows);
        }
        p.screen_mut().set_scrollback(saved);
        lines
    }

    /// Scrolls the view back by `delta` lines (negative = toward the live screen).
    /// Returns the resulting offset.
    pub fn scroll_by(&self, delta: isize) -> usize {
        let mut p = lock(&self.parser);
        let cur = p.screen().scrollback() as isize;
        p.screen_mut().set_scrollback((cur + delta).max(0) as usize);
        p.screen().scrollback()
    }

    /// Jumps back to the live screen.
    pub fn scroll_to_bottom(&self) {
        lock(&self.parser).screen_mut().set_scrollback(0);
    }

    pub fn snapshot(&self) -> Snapshot {
        let p = lock(&self.parser);
        let screen = p.screen();
        let (rows, cols) = screen.size();
        let mut out = Vec::with_capacity(rows.get() as usize);
        for r in 0..rows.get() {
            let mut row = Vec::with_capacity(cols.get() as usize);
            for c in 0..cols.get() {
                row.push(match screen.cell(r, c) {
                    Some(cell) => Cell {
                        text: cell.contents().to_string(),
                        wide: cell.is_wide(),
                        continuation: cell.is_wide_continuation(),
                        style: Style {
                            fg: cell.fgcolor().into(),
                            bg: cell.bgcolor().into(),
                            bold: cell.bold(),
                            dim: cell.dim(),
                            italic: cell.italic(),
                            underline: cell.underline(),
                            inverse: cell.inverse(),
                        },
                    },
                    None => Cell {
                        text: String::new(),
                        wide: false,
                        continuation: false,
                        style: Style::default(),
                    },
                });
            }
            out.push(row);
        }
        Snapshot {
            rows: out,
            cursor: screen.cursor_position(),
            cursor_visible: !screen.hide_cursor() && screen.scrollback() == 0,
            scrolled: screen.scrollback(),
            history: screen.scrollback_len(),
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = lock(&self.child).kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn run(cmd: &[&str]) -> Terminal {
        Terminal::spawn(
            SpawnOptions {
                rows: 24,
                cols: 80,
                cwd: None,
                command: Some(cmd.iter().map(|s| s.to_string()).collect()),
                scrollback: None,
                env: Vec::new(),
            },
            || {},
        )
        .expect("spawn")
    }

    fn screen_text(t: &Terminal) -> String {
        let s = t.snapshot();
        s.text_between((0, 0), (s.rows.len() as u16 - 1, 200))
    }

    fn wait_for(t: &Terminal, what: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let text = screen_text(t);
            if text.contains(what) || Instant::now() > deadline {
                return text;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(unix)]
    #[test]
    fn history_lines_include_scrollback_in_order() {
        let t = run(&[
            "sh",
            "-c",
            "i=1; while [ $i -le 100 ]; do echo line$i; i=$((i+1)); done; sleep 5",
        ]);
        wait_for(&t, "line100");
        let lines = t.history_lines();
        let pos = |what: &str| lines.iter().position(|l| l == what);
        assert_eq!(pos("line1"), Some(0));
        assert!(pos("line50").unwrap() > pos("line49").unwrap());
        assert!(pos("line100").is_some());
        assert_eq!(t.history_len() + 24, lines.len());
        assert_eq!(t.scroll_to(10), 10);
        t.history_lines();
        assert_eq!(t.scroll_to(0), 0, "history_lines restores the view");
        assert_eq!(
            t.scroll_to(usize::MAX),
            t.history_len(),
            "clamped to the history"
        );
    }

    #[cfg(unix)]
    #[test]
    fn reports_mouse_modes() {
        let t = run(&["sh", "-c", r"printf '[?1000h[?1006h'; sleep 5"]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while t.modes().mouse == MouseMode::Off && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let m = t.modes();
        assert_eq!(m.mouse, MouseMode::PressRelease);
        assert!(m.mouse_sgr);
    }

    #[cfg(unix)]
    #[test]
    fn shows_output_colors_and_exit() {
        let t = run(&["sh", "-c", r"printf 'hello\n\033[31mred\033[0m\n'"]);
        let text = wait_for(&t, "red");
        assert!(text.starts_with("hello\nred"), "{text:?}");
        let snap = t.snapshot();
        assert_eq!(snap.rows[1][0].text, "r");
        assert_eq!(snap.rows[1][0].style.fg, Color::Indexed(1));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !t.exited() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(t.exited());
    }

    #[cfg(unix)]
    #[test]
    fn input_reaches_the_program() {
        let t = run(&["cat"]);
        t.write(b"abc\n");
        let text = wait_for(&t, "abc\nabc");
        assert!(text.contains("abc\nabc"), "echo plus cat output: {text:?}");
    }

    #[cfg(unix)]
    #[test]
    fn answers_cursor_position_and_device_queries() {
        let script = r"stty raw -echo; printf '\033[6n'; dd bs=1 count=6 2>/dev/null | od -An -c; \
                       printf '\033[c'; dd bs=1 count=9 2>/dev/null | od -An -c";
        let t = run(&["sh", "-c", script]);
        let text = wait_for(&t, "c");
        let compact: String = text.split_whitespace().collect();
        assert!(compact.contains("033[1;1R"), "cursor report: {text:?}");
        assert!(
            compact.contains("033[?62;22c"),
            "device attributes: {text:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn writing_to_a_program_that_does_not_read_never_blocks() {
        let t = run(&["sleep", "5"]);
        let start = Instant::now();
        t.write(&vec![b'x'; 4 * 1024 * 1024]);
        t.write(b"more");
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[cfg(unix)]
    #[test]
    fn resize_reaches_the_program() {
        let t = run(&["sh", "-c", "sleep 0.6; stty size"]);
        t.resize(10, 40);
        let text = wait_for(&t, "10 40");
        assert!(text.contains("10 40"), "{text:?}");
        assert_eq!(t.snapshot().rows.len(), 10);
    }

    #[cfg(unix)]
    #[test]
    fn scrollback_moves_the_view() {
        let t = run(&["sh", "-c", "seq 1 100"]);
        wait_for(&t, "100");
        let live = screen_text(&t);
        let off = t.scroll_by(10);
        assert_eq!(off, 10);
        let back = screen_text(&t);
        assert_ne!(live, back);
        assert!(t.snapshot().history > 0);
        t.scroll_to_bottom();
        assert_eq!(screen_text(&t), live);
    }

    #[test]
    fn text_between_handles_ranges_and_wide_cells() {
        let t = run(&["sh", "-c", "printf 'one two\\nthree 日本\\n'"]);
        wait_for(&t, "日本");
        let s = t.snapshot();
        assert_eq!(s.text_between((0, 4), (0, 6)), "two");
        assert_eq!(s.text_between((1, 5), (0, 4)), "two\nthree");
        assert!(s.text_between((1, 0), (1, 20)).ends_with("日本"));
    }
}
