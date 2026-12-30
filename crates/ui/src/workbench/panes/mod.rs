//! The pane beside the editor or the Agent view that a program of the user's fills. The
//! `panes` crate runs the program; here its messages turn into what is on screen.
mod area;
pub(super) mod by_claude;
mod canvas;
mod card;
mod command;
mod folders;
pub(crate) mod from_ext;
mod log;
mod made;
mod offer;
mod run;
pub(super) mod servers;
mod settings_card;
mod widgets;

use super::Workbench;
use ::panes::{lock, Format, PointerKind, Program, Source, ToProgram, Tools, Widget};
use agents::mcp::McpServer;
use gpui_kit::*;
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

actions!(panes, [TogglePane]);

/// A program may open files and fill the clipboard only this long after the user did something
/// in its pane.
const AFTER_INPUT: Duration = Duration::from_secs(1);

/// A program the pane can show.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Spec {
    /// Unique, see `panes::manifest::check_name`.
    pub name: String,
    pub title: String,
    pub command: Vec<String>,
    pub source: Source,
}

impl Spec {
    /// The name of the program of `SENNIT_PANE`, which none in the list can have.
    const DEV: &str = "-test";

    /// Whether it is that one: it is not in the list and starts without asking.
    fn is_dev(&self) -> bool {
        cfg!(debug_assertions) && self.name == Self::DEV
    }

    #[cfg(debug_assertions)] // developer aid: compiled out of release builds
    pub(crate) fn from_line(line: &str) -> Self {
        let command: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
        Self {
            name: Self::DEV.into(),
            title: "Test".into(),
            source: Source::Command(command.clone()),
            command,
        }
    }
}

/// What a program may do, for the questions before one runs.
pub(crate) fn rights() -> &'static str {
    if let Some(problem) = lock::problem() {
        problem
    } else if lock::LIMITS_FILES {
        "It has no internet. It can read its own folder, the open project and folders you pick for \
         it, and write only to a folder of its own."
    } else {
        "It has no internet. Otherwise it runs with all your rights: it can read, change and delete \
         your files."
    }
}

/// A picture of the program, ready to draw.
pub(crate) struct Picture {
    image: Arc<RenderImage>,
}

/// The program in the pane.
struct Running {
    spec: Spec,
    /// The project it was started for.
    folder: Option<PathBuf>,
    /// The same as `Workbench::project` names it, with the server it is on.
    project: Option<String>,
    program: Option<Program>,
    /// It said so with its first message.
    ready: bool,
    /// It also said that it has tools.
    has_tools: bool,
    /// It has not read its messages for a while.
    stuck: bool,
    /// Its process is being started.
    starting: bool,
    /// The app ended it and waits for that.
    stopping: bool,
    /// The size it was told, in real pixels, and the scale.
    size: Option<(u32, u32, f32)>,
    look: Option<run::Look>,
    /// The end of what it logged.
    log: VecDeque<String>,
    title: String,
    view: Option<Widget>,
    /// Set while the program draws the pane itself, instead of `view`.
    canvas: Option<canvas::Canvas>,
    pictures: HashMap<String, Picture>,
    /// What the user did in the widgets.
    kept: widgets::Kept,
    offer: Option<offer::Offer>,
    /// Whether the program was told that its pane is on screen.
    visible: bool,
    /// Why there is nothing to see, or no more.
    note: String,
    _events: Task<()>,
    /// Ends it when it does not get ready.
    _ready: Task<()>,
    /// Its code was changed, and it is started again when no reply is running.
    reload: Option<Task<()>>,
}

impl Running {
    /// Whether nothing of it is left.
    fn ended(&self) -> bool {
        self.program.is_none() && !self.starting && !self.stopping
    }
}

pub(crate) struct Panes {
    shown: bool,
    area: area::Area,
    running: Option<Running>,
    /// Started as soon as the one that is there has ended.
    next: Option<Spec>,
    /// The servers for the tools of the programs. Kept while the app runs, so that a program that
    /// is started again has the same.
    tools: HashMap<String, Arc<Tools>>,
    programs: card::Programs,
    files: servers::RunFiles,
    /// The server that the last run of a chat got.
    given: HashMap<i64, McpServer>,
    /// When the user last did something in the pane.
    input: Cell<Option<Instant>>,
}

impl Panes {
    pub(crate) fn new(cx: &mut Context<Workbench>) -> Self {
        let files = servers::RunFiles::new(&super::data_root());
        let old = files.clone();
        cx.background_spawn(async move { old.remove_leftovers() })
            .detach();
        cx.on_app_quit(|this, _| {
            this.panes.files.close();
            async {}
        })
        .detach();
        Self {
            shown: false,
            area: area::Area::new(cx),
            running: None,
            next: None,
            tools: HashMap::new(),
            programs: Default::default(),
            files,
            given: HashMap::new(),
            input: Cell::new(None),
        }
    }

    fn send(&self, message: ToProgram) {
        if matches!(
            message,
            ToProgram::Click { .. }
                | ToProgram::Toggle { .. }
                | ToProgram::Submit { .. }
                | ToProgram::Point { .. }
                | ToProgram::Text { .. }
                | ToProgram::Key { down: true, .. }
                | ToProgram::Pointer {
                    kind: PointerKind::Down | PointerKind::Up,
                    ..
                }
        ) {
            self.input.set(Some(Instant::now()));
        }
        if let Some(program) = self.running.as_ref().and_then(|r| r.program.as_ref()) {
            program.send(&message);
        }
    }

    fn after_input(&self) -> bool {
        self.input.get().is_some_and(|t| t.elapsed() < AFTER_INPUT)
    }
}

pub(super) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &TogglePane, window, cx| this.toggle_pane(window, cx)))
}

/// Decodes a picture. Slow: for worker threads.
fn decode(bytes: &[u8], format: Format) -> Result<Picture, String> {
    let format = match format {
        Format::Png => image::ImageFormat::Png,
        Format::Jpeg => image::ImageFormat::Jpeg,
        Format::Bgra | Format::Rgba => return Err("Send pictures as PNG or JPEG.".into()),
    };
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    // The size in the header was checked already; this is for a file that says two things.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(::panes::limits::MAX_SIDE);
    limits.max_image_height = Some(::panes::limits::MAX_SIDE);
    reader.limits(limits);
    let mut pixels = reader
        .decode()
        .map_err(|e| format!("Could not read the picture: {e}"))?
        .into_rgba8();
    // gpui takes BGRA.
    ::panes::swap_red_blue(&mut pixels);
    Ok(Picture {
        image: Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
    })
}
