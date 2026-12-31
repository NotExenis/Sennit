//! Runs the program in the pane: starts and stops it, follows the project and the look of the app,
//! and takes in what it sends.
use super::super::{data_root, ActiveRun, Workbench};
use super::canvas::{decode_frame, Canvas, Place};
use super::widgets::children;
use super::{decode, folders, Picture, Running, Spec};
use crate::bridge;
use crate::colors::hex;
use ::panes::messages::{SavedBy, PROTOCOL};
use ::panes::{
    limits, lock, Event, FromProgram, Lock, Program, Source, Start, Theme as PaneTheme, ToProgram,
    Widget,
};
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a program gets for its first message. The first start with `npx` or `uv` downloads.
const READY_TIME: Duration = Duration::from_secs(120);
/// How often to look whether a reply is over.
const FREE_TIME: Duration = Duration::from_millis(300);
/// How many lines of the log are kept, and how much of each.
const LOG_LINES: usize = 500;
const LOG_LINE: usize = 1000;

/// What decides the look that programs are told, cheap to compare.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Look {
    dark: bool,
    colors: [Hsla; 4],
    font_size: Pixels,
}

impl Look {
    fn now(theme: &Theme) -> Self {
        Self {
            dark: theme.is_dark(),
            colors: [
                theme.background,
                theme.foreground,
                theme.primary,
                theme.border,
            ],
            font_size: theme.font_size,
        }
    }
}

fn pane_theme(theme: &Theme) -> PaneTheme {
    let colors = [
        ("background", theme.background),
        ("foreground", theme.foreground),
        ("muted", theme.muted_foreground),
        ("border", theme.border),
        ("primary", theme.primary),
        ("success", theme.success),
        ("warning", theme.warning),
        ("danger", theme.danger),
    ];
    PaneTheme {
        dark: theme.is_dark(),
        colors: colors.map(|(n, c)| (n.to_string(), hex(c))).into(),
        font: theme.font_family.to_string(),
        font_size: theme.font_size.into(),
    }
}

/// Where a program keeps its files for a project.
fn data_dir(root: &Path, name: &str, folder: Option<&Path>) -> PathBuf {
    use sha2::{Digest, Sha256};
    let project = folder.map_or("no-project".to_string(), |f| {
        let hash = Sha256::digest(f.to_string_lossy().as_bytes());
        hash.iter().take(8).map(|b| format!("{b:02x}")).collect()
    });
    root.join("panes").join(name).join(project)
}

fn shows_picture(w: &Widget, picture: &str) -> bool {
    matches!(w, Widget::Image { id, .. } if id == picture)
        || children(w).iter().any(|w| shows_picture(w, picture))
}

/// The file a program wants to open, if it is in the project, also after links are followed.
fn file_in_project(folder: &Path, path: &str) -> Option<PathBuf> {
    let path = folder.join(path);
    let (real, folder) = (path.canonicalize().ok()?, folder.canonicalize().ok()?);
    (real.starts_with(folder) && real.is_file()).then_some(path)
}

impl Running {
    /// What the user should know about it, above its content.
    pub(super) fn notice(&self) -> Option<String> {
        if self.program.is_none() {
            Some(self.note.clone())
        } else if self.stuck {
            Some("The program does not respond. You can start it again.".into())
        } else {
            None
        }
    }

    pub(super) fn log(&mut self, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        if self.log.len() == LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(line.chars().take(LOG_LINE).collect());
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        eprintln!("[pane] {line}");
    }
}

impl Workbench {
    /// Shows a program in the pane. The one that is there is ended first.
    pub(crate) fn start_pane(&mut self, spec: Spec, window: &mut Window, cx: &mut Context<Self>) {
        self.panes.shown = true;
        self.panes.area.over = true;
        cx.notify();
        if self.panes.running.as_ref().is_some_and(|r| !r.ended()) {
            // It may hold on to its files until it is gone.
            self.stop_pane(cx);
            self.panes.next = Some(spec);
        } else {
            self.start_pane_now(spec, window, cx);
        }
    }

    pub(super) fn restart_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(spec) = self.panes.running.as_ref().map(|r| r.spec.clone()) {
            self.start_pane(spec, window, cx);
        }
    }

    /// The code of the program was changed. Starts it again as soon as no reply is running: the agent
    /// may not be done, and uses its tools.
    fn reload_when_free(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = cx.spawn_in(window, async move |this, cx| loop {
            let done = this.update_in(cx, |this, window, cx| {
                let Some(r) = &this.panes.running else {
                    return true;
                };
                let busy = |run: &ActiveRun| !run.waiting && Some(&run.cwd) == r.folder.as_ref();
                if this.runs.values().any(busy) {
                    return false;
                }
                if !r.ended() && !r.stopping {
                    // Nobody asked for the pane to come to the front.
                    let (shown, over) = (this.panes.shown, this.panes.area.over);
                    this.restart_pane(window, cx);
                    (this.panes.shown, this.panes.area.over) = (shown, over);
                }
                true
            });
            if !matches!(done, Ok(false)) {
                return;
            }
            cx.background_executor().timer(FREE_TIME).await;
        });
        if let Some(r) = &mut self.panes.running {
            r.reload = Some(task);
        }
    }

    pub(super) fn stop_pane(&mut self, cx: &mut Context<Self>) {
        self.panes.next = None;
        self.end_pane("You stopped the program.".into());
        cx.notify();
    }

    pub(super) fn end_pane(&mut self, why: String) {
        if let Some(r) = &mut self.panes.running {
            if r.ended() || r.stopping {
                return;
            }
            // While it is being started, `pane_started` ends it.
            if let Some(program) = r.program.take() {
                program.stop();
            }
            r.stopping = true;
            r.note = why;
        }
    }

    fn start_pane_now(&mut self, spec: Spec, window: &mut Window, cx: &mut Context<Self>) {
        // One on a server is out of its reach: it is told of no project folder then.
        let folder = self.workspace.clone().filter(|_| self.remote.is_none());
        let project = self.project().map(PathBuf::from);
        let data = data_dir(&data_root(), &spec.name, project.as_deref());
        let theme = cx.theme();
        let look = Look::now(theme);
        let mut running = Running {
            title: spec.title.clone(),
            folder: self.open_project_dir(),
            project: self.project(),
            program: None,
            ready: false,
            has_tools: false,
            stuck: false,
            starting: true,
            stopping: false,
            size: None,
            look: Some(look),
            log: VecDeque::new(),
            view: None,
            canvas: None,
            pictures: HashMap::new(),
            kept: Default::default(),
            offer: None,
            visible: false,
            note: if lock::LIMITS_FILES {
                "Starting… The first time can take a minute.".into()
            } else {
                "Starting…".into()
            },
            _events: Task::ready(()),
            _ready: Task::ready(()),
            reload: None,
            spec,
        };
        let cwd = match self.remote {
            Some(_) => self.root.join("scratch"),
            None => self.agent_cwd(),
        };
        let tools = match self.panes.tools.entry(running.spec.name.clone()) {
            Entry::Occupied(there) => Some(there.get().clone()),
            Entry::Vacant(none) => {
                let _guard = bridge::enter();
                match ::panes::Tools::start() {
                    Ok(tools) => Some(none.insert(tools).clone()),
                    Err(e) => {
                        running.log(&format!("Claude gets no tools: {e}"));
                        None
                    }
                }
            }
        };
        let picked = self.panes.programs.find(&running.spec.name);
        let picked = picked.map(|s| s.folders.clone()).unwrap_or_default();
        let mut env = Vec::new();
        let mut read = folders::own(&running.spec);
        if matches!(running.spec.source, Source::Extension { .. }) {
            env = self.ext.panes.env();
            read.extend(self.ext.panes.helper_place());
        }
        read.extend(picked.values().cloned());
        let mut start = Start {
            command: running.spec.command.clone(),
            folder: cwd,
            env,
            lock: Some(Lock {
                read,
                // Of all projects: a program may keep something for every one.
                write: data.parent().map(Path::to_path_buf).into_iter().collect(),
            }),
            tools,
            hello: ToProgram::Hello {
                protocol: PROTOCOL,
                app: format!("{} {}", crate::brand::APP_NAME, crate::update::CURRENT),
                os: std::env::consts::OS.into(),
                folder: folder.map(|f| f.to_string_lossy().into_owned()),
                data_dir: data.to_string_lossy().into_owned(),
                folders: (picked.iter())
                    .map(|(id, f)| (id.clone(), f.to_string_lossy().into_owned()))
                    .collect(),
                theme: pane_theme(theme),
            },
        };
        // Looks for folders and the program: slow on some drives.
        let started = cx.background_spawn(async move {
            std::fs::create_dir_all(&data)
                .map_err(|e| format!("Could not create the folder for its files: {e}"))?;
            folders::prepare(&mut start, data);
            let _guard = bridge::enter();
            ::panes::start(start).map_err(|e| format!("The program was not started: {e}."))
        });
        running._events = cx.spawn_in(window, async move |this, cx| {
            let mut events = match started.await {
                Ok((program, events)) => {
                    let taken = this.update(cx, |this, cx| this.pane_started(program, cx));
                    if taken.is_err() {
                        return;
                    }
                    events
                }
                Err(why) => {
                    this.update_in(cx, |this, window, cx| {
                        this.pane_event(Event::Exited(why), window, cx)
                    })
                    .ok();
                    return;
                }
            };
            while let Some(event) = events.recv().await {
                // One after the other: a program that is too fast has to wait.
                let taken = match event {
                    Event::Message(FromProgram::Image { id, format }, bytes) => {
                        let picture = cx
                            .background_spawn(async move { decode(&bytes, format) })
                            .await;
                        this.update(cx, |this, cx| this.pane_picture(id, picture, cx))
                    }
                    Event::Message(
                        FromProgram::Frame {
                            seq,
                            format,
                            width,
                            height,
                        },
                        bytes,
                    ) => {
                        let picture = cx
                            .background_spawn(
                                async move { decode_frame(bytes, format, width, height) },
                            )
                            .await;
                        this.update(cx, |this, cx| this.pane_frame(seq, picture, cx))
                    }
                    event => {
                        this.update_in(cx, |this, window, cx| this.pane_event(event, window, cx))
                    }
                };
                if taken.is_err() {
                    break;
                }
            }
        });
        self.panes.running = Some(running);
        cx.notify();
    }

    fn pane_started(&mut self, program: Program, cx: &mut Context<Self>) {
        let Some(r) = &mut self.panes.running else {
            return;
        };
        r.starting = false;
        if r.stopping {
            program.stop();
            return;
        }
        r.program = Some(program);
        let name = r.spec.name.clone();
        r._ready = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READY_TIME).await;
            this.update(cx, |this, cx| {
                let late = |r: &Running| !r.ready && r.spec.name == name;
                if this.panes.running.as_ref().is_some_and(late) {
                    this.end_pane("The program did not say it was ready in time.".into());
                    cx.notify();
                }
            })
            .ok();
        });
        // What it would have been told in the meantime.
        r.size = None;
        r.visible = false;
        cx.notify();
    }

    fn pane_picture(
        &mut self,
        id: String,
        picture: Result<Picture, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = &mut self.panes.running else {
            return;
        };
        let fits = picture.and_then(|p| {
            let (w, h) = p.size();
            let room = |pictures: &HashMap<String, Picture>| {
                let others = pictures.iter().filter(|(other, _)| **other != id);
                limits::room_for(others.map(|(_, p)| p.size()), w, h)
            };
            if room(&r.pictures).is_err() {
                // Those of earlier views: a program may use a new id for every chart.
                let view = r.view.as_ref();
                r.pictures
                    .retain(|id, _| view.is_some_and(|v| shows_picture(v, id)));
            }
            room(&r.pictures).map(|()| p).map_err(|e| e.to_string())
        });
        match fits {
            Ok(picture) => {
                r.pictures.insert(id, picture);
                cx.notify();
            }
            Err(text) => {
                r.log(&text);
                self.panes.send(ToProgram::Error { text });
            }
        }
    }

    fn pane_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let after_input = self.panes.after_input();
        let Some(r) = &mut self.panes.running else {
            return;
        };
        match event {
            // It was told to end; what it still says does not count.
            Event::Message(..) if r.stopping => return,
            Event::Message(message, _) => match message {
                FromProgram::Ready { protocol, tools } => {
                    if protocol != PROTOCOL {
                        let why = format!(
                            "The program speaks version {protocol} of the protocol, and {} speaks version {PROTOCOL}.",
                            crate::brand::APP_NAME
                        );
                        self.end_pane(why);
                    } else {
                        r.ready = true;
                        r.note = "Nothing to show yet.".into();
                        r.has_tools = tools;
                    }
                }
                FromProgram::Title { title } => {
                    r.title = ::panes::manifest::clean_title(&title);
                    if r.title.is_empty() {
                        r.title.clone_from(&r.spec.title);
                    }
                }
                FromProgram::View { root } => {
                    r.kept.new_view(&root);
                    r.view = Some(root);
                    self.panes.end_canvas();
                }
                FromProgram::Canvas { label } => match &mut r.canvas {
                    Some(canvas) => canvas.label = label.into(),
                    None => r.canvas = Some(Canvas::new(label, window, cx)),
                },
                FromProgram::Copy { text } if after_input => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text))
                }
                FromProgram::OpenFile { path, line } if after_input => {
                    self.pane_opens_file(path, line, window, cx)
                }
                FromProgram::Offer { text, image } if after_input => {
                    self.pane_offers(&text, image.as_deref())
                }
                FromProgram::PickFolder { id } if after_input => {
                    self.pick_pane_folder(id, window, cx)
                }
                FromProgram::Copy { .. }
                | FromProgram::PickFolder { .. }
                | FromProgram::OpenFile { .. }
                | FromProgram::Offer { .. } => self.panes.send(ToProgram::Error {
                    text: "This works only right after the user clicked in the pane.".into(),
                }),
                FromProgram::Outdated => {
                    self.reload_when_free(window, cx);
                    return;
                }
                FromProgram::Log { text } => {
                    r.log(&text);
                    if !self.panes.programs.log {
                        return;
                    }
                }
                _ => return,
            },
            Event::Unusable { why, line, seq } => {
                r.log(&format!("{why}: {line}"));
                if r.view.is_none() && r.canvas.is_none() {
                    r.note.clone_from(&why);
                    cx.notify();
                }
                self.panes.send(ToProgram::Error { text: why });
                if let Some(seq) = seq {
                    self.panes.send(ToProgram::Drawn { seq, shown: false });
                }
                return;
            }
            Event::Stuck(stuck) => r.stuck = stuck,
            Event::Log(line) => {
                r.log(&line);
                if !self.panes.programs.log {
                    return;
                }
            }
            Event::Exited(why) => {
                r.program = None;
                r.starting = false;
                // Why the app ended it says more.
                if !std::mem::take(&mut r.stopping) {
                    // Often what went wrong, such as the end of a Python traceback.
                    r.note = match r.log.back() {
                        Some(line) => {
                            let line: String = line.trim().chars().take(300).collect();
                            format!("{why}\n{line}")
                        }
                        None => why,
                    };
                }
                match self.panes.next.take() {
                    Some(next) if self.may_still_start(&next) => {
                        self.start_pane_now(next, window, cx)
                    }
                    _ => self.clear_ended_pane(),
                }
            }
        }
        cx.notify();
    }

    fn pane_opens_file(
        &mut self,
        path: String,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.workspace.clone().filter(|_| self.remote.is_none()) else {
            self.panes.send(ToProgram::Error {
                text: "No files can be opened here.".into(),
            });
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_spawn(async move { file_in_project(&folder, &path) })
                .await;
            this.update_in(cx, |this, window, cx| match found {
                Some(path) => {
                    this.open_file_at(path, line.map(|l| l.saturating_sub(1)), window, cx)
                }
                None => this.panes.send(ToProgram::Error {
                    text: "There is no such file in the project.".into(),
                }),
            })
            .ok();
        })
        .detach();
    }

    /// Called on every render: a program may draw in the app's colors.
    pub(super) fn follow_app(&mut self, cx: &mut Context<Self>) {
        let Some(r) = &mut self.panes.running else {
            return;
        };
        let look = Look::now(cx.theme());
        if r.look.replace(look) != Some(look) {
            let theme = pane_theme(cx.theme());
            self.panes.send(ToProgram::Theme(theme));
        }
    }

    /// Measures the pane, for programs that draw to its size.
    pub(super) fn pane_size_probe(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        canvas(
            move |bounds, window, cx| {
                let scale = window.scale_factor();
                let (width, height) = Place::of(bounds, scale).size;
                let size = (width, height, scale);
                me.update(cx, |this, _| {
                    if let Some(r) = &mut this.panes.running {
                        if r.size.replace(size) != Some(size) {
                            let (width, height, scale) = size;
                            this.panes.send(ToProgram::Size {
                                width,
                                height,
                                scale,
                            });
                        }
                    }
                })
                .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// Tells the program about a file that was written, by a chat or the user.
    pub(crate) fn pane_file_written(&self, path: &Path, by: Option<i64>) {
        if self
            .workspace
            .as_ref()
            .is_some_and(|folder| path.starts_with(folder))
        {
            self.panes.send(ToProgram::Saved {
                path: path.to_string_lossy().into_owned(),
                by: if by.is_some() {
                    SavedBy::Agent
                } else {
                    SavedBy::User
                },
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn each_project_has_its_own_files() {
        let dir = |folder: Option<&str>| data_dir(Path::new("d"), "tutor", folder.map(Path::new));
        assert_ne!(dir(Some("a")), dir(Some("b")));
        assert_eq!(dir(Some("a")), dir(Some("a")));
        assert!(dir(None).starts_with(Path::new("d").join("panes").join("tutor")));
    }

    #[core::prelude::v1::test]
    fn pictures_are_found_in_the_view() {
        let image = |id: &str| -> Widget {
            serde_json::from_value(serde_json::json!({"type": "image", "id": id})).unwrap()
        };
        let view = Widget::Column {
            children: vec![Widget::Row {
                children: vec![image("a")],
            }],
        };
        assert!(shows_picture(&view, "a") && !shows_picture(&view, "b"));
    }

    #[core::prelude::v1::test]
    fn only_files_of_the_project_are_opened() {
        let d = std::env::temp_dir().join(format!("sennit-test-pane-open-{}", std::process::id()));
        let project = d.join("project");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("src").join("a.py"), "").unwrap();
        std::fs::write(d.join("secret.txt"), "").unwrap();
        let open = |path: &str| file_in_project(&project, path);
        assert!(open("src/a.py").is_some());
        assert!(open("../secret.txt").is_none());
        assert!(open(&d.join("secret.txt").to_string_lossy()).is_none());
        assert!(open("src").is_none());
        assert!(open("missing.py").is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
