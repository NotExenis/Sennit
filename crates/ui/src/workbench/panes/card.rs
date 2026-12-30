//! The user's pane programs: the list in Settings > Panes, the question before one runs, and what
//! the pane offers when nothing runs. A command runs only after the user saw it as it is.
use super::super::settings_view::PANES_TAB;
use super::super::{Screen, Workbench};
use super::command::{
    check_title, command_now, from_project, join_command, read_manifest, shown_command,
    typed_command,
};
use super::{rights, Spec};
use crate::shape::Corners as _;
use crate::widgets::{banner, empty_state, section_label};
use ::panes::{saved, Saved, Source};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::InputState;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::*;
use gpui_kit::*;
use serde_json::Value;
use store::Db;

/// Where the list is stored.
pub(super) const LIST_KEY: &str = "pane_programs";

/// A command that waits for the user's yes. Exactly this command is saved and started.
struct Ask {
    program: Saved,
    command: Vec<String>,
    /// Its entry in the list as it was when the user began, unless it is new.
    was: Option<Saved>,
    /// Asked in the pane, because it is about to start. Otherwise in the settings.
    start: bool,
}

/// The boxes to add a program by hand or to change one.
pub(super) struct Form {
    pub(super) title: Entity<InputState>,
    pub(super) command: Entity<InputState>,
    /// The program that is changed, as it was when the user began.
    pub(super) editing: Option<Saved>,
}

/// The user's programs, and what is going on with them. The list is a copy: another window, which is
/// another process, may change it, so it is read again before every change and every start.
#[derive(Default)]
pub(super) struct Programs {
    pub(super) list: Vec<Saved>,
    /// The programs that extensions bring now.
    pub(super) found: Vec<Saved>,
    /// Entries that could not be read. They are kept as they are.
    pub(super) unread: Vec<Value>,
    /// The project that was open when this last looked. `None`: it has not looked yet.
    project: Option<Option<String>>,
    ask: Option<Ask>,
    pub(super) form: Option<Form>,
    /// Said in the settings.
    pub(super) notice: String,
    /// Why a program could not be started, said in the pane.
    problem: Option<String>,
    /// The pane shows the log instead of the program.
    pub(super) log: bool,
    pub(super) log_scroll: ScrollHandle,
    /// Reads a `pane.toml`. A new one ends the one before.
    reading: Option<Task<()>>,
}

/// A free name for a program that has only a title.
pub(super) fn name_for(title: &str, list: &[Saved], taken: impl Fn(&str) -> bool) -> String {
    let words: Vec<_> = title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    // Room for a number, see `manifest::check_name`.
    let mut name: String = words.join("-").to_lowercase().chars().take(36).collect();
    if name.is_empty() {
        name = "program".into();
    }
    let free = |n: &String| !list.iter().any(|s| s.name.eq_ignore_ascii_case(n)) && !taken(n);
    if free(&name) {
        return name;
    }
    (2..)
        .map(|i| format!("{name}-{i}"))
        .find(free)
        .unwrap_or(name)
}

/// The program would run on this computer, where the project is not.
const ON_SERVER: &str = "Programs start only in projects on this computer, not in one on a server.";

/// Why a program may not start, given its entry in the list as it is stored now.
fn refusal(remote: bool, spec: &Spec, entry: Option<&Saved>) -> Option<String> {
    if remote {
        return Some(ON_SERVER.into());
    }
    let agreed = spec.is_dev() || entry.is_some_and(|s| s.is_approved(&spec.command));
    (!agreed).then(|| changed_elsewhere(&spec.title))
}

pub(super) fn changed_elsewhere(title: &str) -> String {
    format!("“{title}” was not started. It was changed or removed in the meantime.")
}

/// Which program was open in a project.
fn open_key(project: Option<&str>) -> String {
    format!("pane_open:{}", project.unwrap_or_default())
}

/// Changes the stored list, starting from what is stored now.
fn change_list<T>(
    db: &Db,
    found: &[Saved],
    change: impl FnOnce(&mut Vec<Saved>) -> Result<T, String>,
) -> Result<T, String> {
    db.update_setting(LIST_KEY, |text| {
        let (mut list, unread) = saved::read(&text.unwrap_or_default());
        saved::add_found(&mut list, found);
        let changed = change(&mut list).and_then(|done| {
            let text = saved::write(&list, &unread).map_err(|e| e.to_string())?;
            Ok((text, done))
        });
        match changed {
            Ok((text, done)) => (Some(text), Ok(done)),
            Err(e) => (None, Err(e)),
        }
    })
    .map_err(|e| format!("Could not save the list: {e}"))?
}

/// The program in the pane, as seen by what may happen to it.
#[derive(Clone, Copy)]
struct Shown {
    /// It is in the list.
    listed: bool,
    /// It is the one of `SENNIT_PANE`.
    dev: bool,
    /// It was started for the project that is open.
    same_project: bool,
    ended: bool,
    /// The user or the app ended it, and it is not gone yet.
    stopping: bool,
    visible: bool,
}

#[derive(Debug, PartialEq)]
enum AfterSwitch {
    Keep,
    /// Nothing runs any more; its last content goes.
    Clear,
    End,
    /// Ends it and starts it for the new project.
    Follow,
}

#[derive(Debug, PartialEq)]
enum Again {
    /// With the command the list or its `pane.toml` has now, if the user agreed to that.
    FromList,
    AsItWas,
    /// It was removed.
    No,
}

impl Shown {
    /// What happens to it when a project is opened.
    fn after_switch(self) -> AfterSwitch {
        match self {
            Shown {
                same_project: true, ..
            } => AfterSwitch::Keep,
            Shown { ended: true, .. } => AfterSwitch::Clear,
            Shown {
                dev: true,
                visible: true,
                stopping: false,
                ..
            } => AfterSwitch::Follow,
            _ => AfterSwitch::End,
        }
    }

    fn again(self) -> Again {
        match self {
            Shown { dev: true, .. } => Again::AsItWas,
            Shown { listed: true, .. } => Again::FromList,
            _ => Again::No,
        }
    }

    /// Whether its last content and the arrow to start it again stay.
    fn stays(self) -> bool {
        !self.ended || (self.same_project && self.again() != Again::No)
    }
}

impl Programs {
    pub(super) fn find(&self, name: &str) -> Option<&Saved> {
        self.list.iter().find(|s| s.name == name)
    }

    /// Why a program could not be started.
    pub(super) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Another program starts: what was going on for the one before does not count any more.
    pub(super) fn forget_start(&mut self) {
        self.log = false;
        self.problem = None;
        self.ask.take_if(|a| a.start);
        self.reading = None;
    }

    pub(super) fn read(&mut self, db: &Db) -> Result<(), String> {
        let text = db
            .get_setting(LIST_KEY)
            .map_err(|e| format!("Could not read the list of programs: {e}"))?;
        (self.list, self.unread) = saved::read(&text.unwrap_or_default());
        saved::add_found(&mut self.list, &self.found);
        self.list.retain(|s| saved::usable(s, &self.found));
        Ok(())
    }

    /// The names of the stored programs of an extension.
    pub(super) fn stored_of(&self, db: &Db, ext_id: &str) -> Vec<String> {
        let text = db.get_setting(LIST_KEY).ok().flatten().unwrap_or_default();
        let list = saved::read(&text).0.into_iter();
        list.filter(|s| matches!(&s.source, Source::Extension { id, .. } if id == ext_id))
            .map(|s| s.name)
            .collect()
    }
}

impl Workbench {
    pub(super) fn change_programs<T>(
        &mut self,
        change: impl FnOnce(&mut Vec<Saved>) -> Result<T, String>,
    ) -> Result<T, String> {
        let done = change_list(&self.db, &self.panes.programs.found, change);
        // If this fails, the next change or start says so.
        let _ = self.panes.programs.read(&self.db);
        done
    }

    /// Called on every render: a program works for one project. Opening a project starts nothing
    /// but the program the user left open there, if they switched that on for it.
    pub(super) fn follow_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.programs.project.as_ref() != Some(&self.project()) {
            cx.defer_in(window, Self::pane_project_changed);
        }
    }

    fn pane_project_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.project();
        let programs = &mut self.panes.programs;
        if programs.project.as_ref() == Some(&project) {
            return;
        }
        programs.project = Some(project);
        programs.reading = None;
        programs.problem = None;
        programs.ask.take_if(|a| a.start);
        if let Err(e) = programs.read(&self.db) {
            programs.notice = e;
        }
        self.end_other_project();
        if self.workspace.is_some() && self.remote.is_none() {
            if let Some(name) = self.last_program().filter(|s| s.on).map(|s| s.name.clone()) {
                // A narrow window has room for one of the two, and the user did not ask.
                let over = self.panes.area.over;
                self.panes.shown = true;
                self.read_and_start(name, over, window, cx);
            }
        }
        cx.notify();
    }

    fn shown_program(&self) -> Option<Shown> {
        let r = self.panes.running.as_ref()?;
        Some(Shown {
            listed: self.panes.programs.find(&r.spec.name).is_some(),
            dev: r.spec.is_dev(),
            same_project: r.project == self.project(),
            ended: r.ended(),
            stopping: r.stopping,
            visible: r.visible,
        })
    }

    fn end_other_project(&mut self) {
        self.panes.next = None;
        let Some(shown) = self.shown_program() else {
            return;
        };
        match shown.after_switch() {
            AfterSwitch::Keep => {}
            AfterSwitch::Clear => self.panes.running = None,
            AfterSwitch::End => self.end_pane("Another project was opened.".into()),
            AfterSwitch::Follow => {
                self.end_pane("Another project was opened.".into());
                self.panes.next = self.panes.running.as_ref().map(|r| r.spec.clone());
            }
        }
    }

    /// Removes what is left of a program that was removed or belongs to another project.
    pub(super) fn clear_ended_pane(&mut self) {
        if self.shown_program().is_some_and(|s| !s.stays()) {
            self.panes.running = None;
        }
    }

    /// Says why nothing starts in a project on a server.
    pub(super) fn refuse_remote(&mut self) -> bool {
        let remote = self.remote.is_some();
        if remote {
            self.panes.programs.problem = Some(ON_SERVER.into());
        }
        remote
    }

    /// Whether a program that had to wait for another one to end may start: in the meantime it may
    /// have been removed or changed.
    pub(super) fn may_still_start(&mut self, spec: &Spec) -> bool {
        let programs = &mut self.panes.programs;
        let read = programs.read(&self.db);
        let entry = programs.find(&spec.name).filter(|_| read.is_ok());
        let refused = refusal(self.remote.is_some(), spec, entry);
        let may = refused.is_none();
        if !may {
            programs.problem = refused;
        }
        may
    }

    /// The program that was open in this project.
    fn last_program(&self) -> Option<&Saved> {
        let key = open_key(self.project().as_deref());
        let name = self.db.get_setting(&key).ok().flatten()?;
        self.panes.programs.find(&name)
    }

    /// The user opened the pane: what was in it in this project comes back.
    pub(super) fn pane_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let programs = &self.panes.programs;
        if self.panes.running.is_some() || programs.ask.as_ref().is_some_and(|a| a.start) {
            return;
        }
        // Another window may have added it. A failure is told when it is started.
        let _ = self.panes.programs.read(&self.db);
        if let Some(name) = self.last_program().map(|s| s.name.clone()) {
            self.open_program(name, window, cx);
        }
    }

    /// Whether this program is in the pane and runs, or is being started.
    pub(super) fn program_runs(&self, name: &str) -> bool {
        let running = self.panes.running.as_ref();
        running.is_some_and(|r| r.spec.name == name && !r.ended() && !r.stopping)
    }

    /// Shows a program of the list in the pane, and starts it when it does not run.
    pub(super) fn open_program(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.screen = Screen::Workbench;
        self.panes.shown = true;
        self.panes.area.over = true;
        self.panes.programs.forget_start();
        if !self.program_runs(&name) {
            self.read_and_start(name, true, window, cx);
        }
        cx.notify();
    }

    /// Starts the program in the pane again, with the command its `pane.toml` has now.
    pub(super) fn pane_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = self.panes.programs.read(&self.db);
        let (Some(shown), Some(r)) = (self.shown_program(), &self.panes.running) else {
            return;
        };
        let (name, title) = (r.spec.name.clone(), r.spec.title.clone());
        self.panes.programs.problem = read.err();
        if self.panes.programs.problem.is_none() {
            match shown.again() {
                Again::FromList => self.read_and_start(name, true, window, cx),
                Again::AsItWas => self.restart_pane(window, cx),
                Again::No => {
                    self.panes.programs.problem = Some(changed_elsewhere(&title));
                    self.clear_ended_pane();
                }
            }
        }
        cx.notify();
    }

    /// Starts a program if the user agreed to the command it has now, and asks otherwise.
    fn read_and_start(
        &mut self,
        name: String,
        over: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A question from before may show a command that is gone.
        self.panes.programs.ask.take_if(|a| a.start);
        if self.refuse_remote() {
            return;
        }
        let read = self.panes.programs.read(&self.db);
        let program = match (read, self.panes.programs.find(&name)) {
            (Ok(()), Some(program)) => program.clone(),
            (Err(e), _) => {
                self.panes.programs.problem = Some(e);
                return;
            }
            (_, None) => {
                self.panes.programs.problem = Some(changed_elsewhere(&name));
                return;
            }
        };
        let project = self.project();
        self.panes.programs.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let source = program.source.clone();
            let command = cx
                .background_spawn(async move { command_now(&source) })
                .await;
            this.update_in(cx, |this, window, cx| {
                if this.project() != project {
                    return;
                }
                let read = this.panes.programs.read(&this.db);
                // The approval that counts is the one stored now.
                let now = this.panes.programs.find(&name).cloned();
                let now = now.filter(|now| read.is_ok() && now.source == program.source);
                let programs = &mut this.panes.programs;
                match (command, now) {
                    (_, None) => programs.problem = Some(changed_elsewhere(&program.title)),
                    (Err(e), _) => {
                        programs.problem = Some(format!("“{}” was not started. {e}", program.title))
                    }
                    (Ok(command), Some(now)) if now.is_approved(&command) => {
                        this.start_program(&now, command, window, cx);
                        this.panes.area.over = over;
                    }
                    (Ok(command), Some(now)) => {
                        programs.ask = Some(Ask {
                            program: now.clone(),
                            command,
                            was: Some(now),
                            start: true,
                        })
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn start_program(
        &mut self,
        program: &Saved,
        command: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = open_key(self.project().as_deref());
        let _ = self.db.set_setting(&key, &program.name);
        let spec = Spec {
            name: program.name.clone(),
            title: program.title.clone(),
            command,
            source: program.source.clone(),
        };
        self.start_pane(spec, window, cx);
    }

    /// The user agreed to the command that was shown.
    fn agree(&mut self, start: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The button that was pressed belongs to the question it was drawn with.
        let Some(ask) = self.panes.programs.ask.take_if(|a| a.start == start) else {
            return;
        };
        let mut program = ask.program;
        program.approved = Some(ask.command.clone());
        match self.keep_program(program.clone(), ask.was.as_ref()) {
            Ok(()) if start => self.start_program(&program, ask.command, window, cx),
            Ok(()) => {
                self.panes.programs.form = None;
                let runs = self.program_runs(&program.name);
                self.panes.programs.notice = if runs {
                    "Saved. Start the program again to use the new command.".into()
                } else {
                    "Saved.".into()
                };
            }
            Err(e) if start => self.panes.programs.problem = Some(e),
            Err(e) => self.panes.programs.notice = e,
        }
        cx.notify();
    }

    /// Saves a program that is new or was `was`. With another command it is another program to
    /// Claude: runs that began before cannot reach it. The yes to a command is also one to Claude using
    /// its tools.
    pub(super) fn keep_program(
        &mut self,
        program: Saved,
        was: Option<&Saved>,
    ) -> Result<(), String> {
        let name = program.name.clone();
        let agreed =
            program.approved.is_some() && was.map(|w| &w.approved) != Some(&program.approved);
        // A question in the pane was about what it was before.
        self.panes.programs.ask.take_if(|a| a.program.name == name);
        let another = self.change_programs(|list| match was {
            Some(was) => saved::change(list, was, program),
            // Something of an earlier program with this name may be left.
            None => saved::add(list, program)
                .map(|()| true)
                .map_err(|e| e.to_string()),
        })?;
        if another {
            self.panes.tools.remove(&name);
            self.forget_pane_permission(&name);
        }
        if agreed {
            self.allow_pane_tools(&name);
        }
        Ok(())
    }

    pub(super) fn start_with_project(&mut self, name: &str, on: bool) {
        let done = self.change_programs(|list| {
            if let Some(s) = list.iter_mut().find(|s| s.name == name) {
                s.on = on;
            }
            Ok(())
        });
        self.panes.programs.notice = done.err().unwrap_or_default();
    }

    pub(super) fn remove_program(&mut self, name: &str, cx: &mut Context<Self>) {
        self.panes.programs.notice = self
            .change_programs(|list| {
                list.retain(|s| s.name != name);
                Ok(())
            })
            .err()
            .unwrap_or_default();
        self.forget_pane_permission(name);
        self.panes.tools.remove(name);
        self.panes.next.take_if(|s| s.name == name);
        let programs = &mut self.panes.programs;
        programs.reading = None;
        programs.ask.take_if(|a| a.program.name == name);
        programs
            .form
            .take_if(|f| f.editing.as_ref().is_some_and(|s| s.name == name));
        if self
            .panes
            .running
            .as_ref()
            .is_some_and(|r| r.spec.name == name)
        {
            self.end_pane("The program was removed.".into());
            self.clear_ended_pane();
        }
        cx.notify();
    }

    pub(super) fn pick_program_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose the folder of the program (contains pane.toml)".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await.ok().and_then(Result::ok).flatten();
            let Some(folder) = picked.and_then(|l| l.into_iter().next()) else {
                return;
            };
            let from = folder.clone();
            let read = cx
                .background_spawn(async move { read_manifest(&from) })
                .await;
            this.update(cx, |this, cx| {
                this.panes.programs.form = None;
                this.offer_program(read.map(|(manifest, command)| {
                    let source = Source::Folder(folder);
                    let program = Saved {
                        name: manifest.name,
                        title: manifest.title,
                        source,
                        on: false,
                        approved: None,
                        project: None,
                        folders: Default::default(),
                    };
                    (program, command, None)
                }));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks in the settings whether to save a program with this command.
    fn offer_program(&mut self, new: Result<(Saved, Vec<String>, Option<Saved>), String>) {
        let programs = &mut self.panes.programs;
        let new = programs.read(&self.db).and(new);
        let new = new.and_then(|(program, command, was)| {
            if was.is_none() {
                // Before the user reads a command that cannot be saved anyway.
                saved::add(&mut programs.list.clone(), program.clone())
                    .map_err(|e| e.to_string())?;
            }
            Ok((program, command, was))
        });
        match new {
            Ok((program, command, was)) => {
                programs.notice.clear();
                programs.ask = Some(Ask {
                    program,
                    command,
                    was,
                    start: false,
                });
            }
            Err(e) => programs.notice = e,
        }
    }

    pub(super) fn edit_program(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let read = self.panes.programs.read(&self.db);
        match self.panes.programs.find(name).cloned() {
            Some(program) => self.open_form(Some(program), window, cx),
            None => self.panes.programs.notice = "The program is no longer in the list.".into(),
        }
        if let Err(e) = read {
            self.panes.programs.notice = e;
        }
        cx.notify();
    }

    pub(super) fn open_form(
        &mut self,
        editing: Option<Saved>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, command) = editing.as_ref().map_or_else(Default::default, |s| {
            let command = match &s.source {
                Source::Command(command) => join_command(command),
                Source::Folder(_) | Source::Extension { .. } => String::new(),
            };
            (s.title.clone(), command)
        });
        let mut input = |hint: &'static str, value: String| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(hint);
                state.set_value(value, window, cx);
                state
            })
        };
        let programs = &mut self.panes.programs;
        programs.form = Some(Form {
            title: input("Title, e.g. Backtest", title),
            command: input("Command, e.g. python and the full path of a file", command),
            editing,
        });
        programs.ask.take_if(|a| !a.start);
        programs.notice.clear();
        cx.notify();
    }

    pub(super) fn submit_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.panes.programs.form else {
            return;
        };
        let title = check_title(&form.title.read(cx).value());
        let line = form.command.read(cx).value().to_string();
        let old = form.editing.clone();
        let new = title.and_then(|title| match old {
            // Its command is in the `pane.toml`; only the title can be changed here.
            Some(old) if !matches!(old.source, Source::Command(_)) => {
                self.save_title(title, old)?;
                Ok(None)
            }
            Some(old) => {
                let command = typed_command(&line)?;
                if old.is_approved(&command) {
                    self.save_title(title, old)?;
                    return Ok(None);
                }
                let program = Saved {
                    title,
                    source: Source::Command(command.clone()),
                    ..old.clone()
                };
                Ok(Some((program, command, Some(old))))
            }
            None => {
                let command = typed_command(&line)?;
                self.panes.programs.read(&self.db)?;
                let program = Saved {
                    name: name_for(&title, &self.panes.programs.list, |_| false),
                    title,
                    source: Source::Command(command.clone()),
                    on: false,
                    approved: None,
                    project: None,
                    folders: Default::default(),
                };
                Ok(Some((program, command, None)))
            }
        });
        if let Some(new) = new.transpose() {
            self.offer_program(new);
        }
        cx.notify();
    }

    /// Without a question: the command stays the one the user agreed to.
    fn save_title(&mut self, title: String, old: Saved) -> Result<(), String> {
        let new = Saved {
            title,
            ..old.clone()
        };
        self.keep_program(new, Some(&old))?;
        self.panes.programs.form = None;
        self.panes.programs.notice = "Saved.".into();
        Ok(())
    }

    /// A command that waits for the user's yes, and what the yes means.
    pub(super) fn command_details(
        &self,
        program: &Saved,
        command: &[String],
        before: Option<&Vec<String>>,
        theme: &Theme,
    ) -> Div {
        let code = |command: &[String]| {
            div()
                .px_3()
                .py_2()
                .corners_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .font_family(theme.mono_font_family.clone())
                .text_sm()
                .text_color(theme.foreground)
                .child(div().min_w_0().child(shown_command(command)))
        };
        let small = |text: &'static str| {
            div()
                .min_w_0()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(before.map(|old| {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(small("Before:"))
                    .child(code(old))
                    .child(small("Now:"))
            }))
            .child(code(command))
            .child(banner(
                format!("{} Go on only if you trust it.", rights()),
                theme.warning,
            ))
            .children(from_project(command).map(|t| banner(t, theme.warning)))
            .child(small(
                "It works in the folder of the open project. From then on Claude can open and reload it and use \
                 its tools there without asking. If this command changes, you are asked again.",
            ))
            .child(small(match program.source {
                Source::Extension { .. } => {
                    "It comes with an extension. If its files change after the install, it does not start."
                }
                _ => "Changes inside the program's own files are not noticed.",
            }))
    }

    /// The question with the full command, for the settings or the pane.
    pub(super) fn view_ask(
        &self,
        start: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let programs = &self.panes.programs;
        let ask = programs.ask.as_ref().filter(|a| a.start == start)?;
        let title = &ask.program.title;
        let before = ask.was.as_ref().and_then(|w| w.approved.as_ref());
        let heading = match (before.is_some(), start) {
            (true, _) => format!("The command of “{title}” changed"),
            (false, true) => format!("Start “{title}”?"),
            (false, false) => format!("Add “{title}”?"),
        };
        let yes = match (start, ask.was.is_some()) {
            (true, _) => "Allow and start",
            (false, true) => "Allow and save",
            (false, false) => "Add",
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(heading),
                )
                .child(self.command_details(&ask.program, &ask.command, before, theme))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new(("pane-agree", start as usize))
                                .small()
                                .primary()
                                .label(yes)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.agree(start, window, cx)
                                })),
                        )
                        .child(
                            Button::new(("pane-disagree", start as usize))
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.panes.programs.ask = None;
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    /// The title in the header: a menu to change the program and to see the log.
    pub(super) fn pane_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.panes.running.as_ref();
        let title = running.map_or("Pane".to_string(), |r| r.title.clone());
        // What the buttons next to it leave free.
        let width = running
            .and_then(|r| r.size)
            .map_or(280., |(width, _, scale)| width as f32 / scale);
        let current = running.map(|r| r.spec.name.clone());
        let programs: Vec<_> = self
            .panes
            .programs
            .list
            .iter()
            .map(|s| (s.name.clone(), s.title.clone()))
            .collect();
        let log = running.map(|_| self.panes.programs.log);
        let me = cx.entity().downgrade();
        Button::new("pane-menu")
            .ghost()
            .small()
            .max_w(px((width - 130.).max(120.)))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(section_label(title, theme)),
                    )
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .xsmall()
                            .text_color(theme.muted_foreground),
                    ),
            )
            .dropdown_menu(move |mut menu, _, _| {
                type Act = fn(&mut Workbench, String, &mut Window, &mut Context<Workbench>);
                let item = |label: &str, name: &str, act: Act| {
                    let (me, name) = (me.clone(), name.to_string());
                    PopupMenuItem::new(label.to_string()).on_click(move |_, window, cx| {
                        me.update(cx, |this, cx| act(this, name.clone(), window, cx))
                            .ok();
                    })
                };
                for (name, title) in &programs {
                    menu = menu.item(
                        item(title, name, Workbench::open_program)
                            .checked(current.as_ref() == Some(name)),
                    );
                }
                if !programs.is_empty() {
                    menu = menu.separator();
                }
                if let Some(shown) = log {
                    menu = menu.item(
                        item("Show the log", "", |this, _, _, cx| {
                            this.show_pane_log(!this.panes.programs.log, cx)
                        })
                        .checked(shown),
                    );
                }
                menu.item(item("Add or change programs…", "", |this, _, _, cx| {
                    this.show_pane_settings(cx)
                }))
            })
    }

    fn show_pane_settings(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.panes.programs.read(&self.db) {
            self.panes.programs.notice = e;
        }
        self.settings_tab = PANES_TAB;
        self.screen = Screen::Settings;
        cx.notify();
    }

    pub(super) fn stop_pressed(&mut self, cx: &mut Context<Self>) {
        self.panes.programs.problem = None;
        // Nor may one that is just being read start after this.
        self.panes.programs.reading = None;
        self.stop_pane(cx);
    }

    /// Why the last start did not work.
    pub(super) fn pane_problem(&self) -> Option<String> {
        self.panes.programs.problem.clone()
    }

    /// Whether a question or the log is where the program would be.
    pub(super) fn pane_covered(&self) -> bool {
        let programs = &self.panes.programs;
        programs.log || programs.ask.as_ref().is_some_and(|a| a.start)
    }

    /// What is in the pane instead of the program: the question before a start, or the log.
    pub(super) fn view_instead(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(ask) = self.view_ask(true, theme, cx) {
            let ask = div()
                .id("pane-ask")
                .size_full()
                .overflow_y_scroll()
                .p_3()
                .child(ask);
            return Some(ask.into_any_element());
        }
        self.view_pane_log(theme, cx)
    }

    /// The pane without a program: what the user can open.
    pub(super) fn view_no_program(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let list = &self.panes.programs.list;
        let hint = if list.is_empty() {
            "Programs you add can show their own content here."
        } else {
            "Choose what to show here."
        };
        let rows = list.iter().enumerate().map(|(i, s)| {
            let name = s.name.clone();
            div()
                .id(("pane-pick", i))
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .corners_md()
                .border_1()
                .border_color(theme.border)
                .hover(|d| d.bg(theme.muted))
                .cursor_pointer()
                .text_sm()
                .child(
                    Icon::new(IconName::Play)
                        .small()
                        .text_color(theme.muted_foreground),
                )
                .child(div().flex_1().min_w_0().truncate().child(s.title.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_program(name.clone(), window, cx)
                }))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .id("pane-empty")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(
                empty_state(IconName::Frame, "No program open", hint, theme)
                    .flex_none()
                    .pb_4(),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(320.))
                    .px_4()
                    .pb_8()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .children(rows)
                    .child(
                        Button::new("pane-add")
                            .small()
                            .icon(Icon::new(IconName::Plus))
                            .label("Add a program")
                            .on_click(cx.listener(|this, _, _, cx| this.show_pane_settings(cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by_hand(name: &str, command: &str) -> Saved {
        let command: Vec<String> = command.split(' ').map(String::from).collect();
        Saved {
            name: name.into(),
            title: name.to_uppercase(),
            source: Source::Command(command.clone()),
            on: false,
            approved: Some(command),
            project: None,
            folders: Default::default(),
        }
    }

    #[core::prelude::v1::test]
    fn what_happens_to_the_program_in_the_pane() {
        let runs = Shown {
            listed: true,
            dev: false,
            same_project: true,
            ended: false,
            stopping: false,
            visible: true,
        };
        let removed = Shown {
            listed: false,
            ..runs
        };
        let dev = Shown {
            dev: true,
            ..removed
        };
        let away = |s: Shown| Shown {
            same_project: false,
            ..s
        };
        let ended = |s: Shown| Shown { ended: true, ..s };
        let stopping = |s: Shown| Shown {
            stopping: true,
            ..s
        };
        let unseen = |s: Shown| Shown {
            visible: false,
            ..s
        };
        use {AfterSwitch::*, Again::*};
        // What it is, after a project was opened, on Restart, and whether it stays.
        #[rustfmt::skip]
        let table = [
            ("it runs", runs, Keep, FromList, true),
            ("it ended", ended(runs), Keep, FromList, true),
            ("another project", away(runs), End, FromList, true),
            ("ended, another project", ended(away(runs)), Clear, FromList, false),
            ("removed, not gone yet", stopping(removed), Keep, No, true),
            ("removed", ended(removed), Keep, No, false),
            ("removed, another project", away(removed), End, No, true),
            ("removed and ended, another project", ended(away(removed)), Clear, No, false),
            ("SENNIT_PANE", dev, Keep, AsItWas, true),
            ("SENNIT_PANE ended", ended(dev), Keep, AsItWas, true),
            ("SENNIT_PANE, another project", away(dev), Follow, AsItWas, true),
            ("SENNIT_PANE unseen", unseen(away(dev)), End, AsItWas, true),
            ("SENNIT_PANE stopped", stopping(away(dev)), End, AsItWas, true),
        ];
        for (what, shown, after, again, stays) in table {
            assert_eq!(shown.after_switch(), after, "{what}");
            assert_eq!(shown.again(), again, "{what}");
            assert_eq!(shown.stays(), stays, "{what}");
        }
    }

    #[core::prelude::v1::test]
    fn only_an_agreed_command_starts_and_none_on_a_server() {
        let tutor = by_hand("tutor", "tutor");
        let spec = |name: &str, command: &str| Spec {
            name: name.into(),
            title: "Tutor".into(),
            command: vec![command.into()],
            source: Source::Command(Vec::new()),
        };
        let asked = spec("tutor", "tutor");
        assert_eq!(refusal(false, &asked, Some(&tutor)), None);
        assert_eq!(refusal(true, &asked, Some(&tutor)).unwrap(), ON_SERVER);
        assert!(refusal(false, &spec("tutor", "other"), Some(&tutor)).is_some());
        assert!(refusal(false, &asked, None).is_some());
        // The one of `SENNIT_PANE`, and no program of the user can have its name.
        let dev = spec(Spec::DEV, "x");
        assert_eq!(refusal(false, &dev, None).is_none(), cfg!(debug_assertions));
        assert!(refusal(true, &dev, None).is_some());
        let mut list = vec![];
        assert!(saved::add(&mut list, by_hand(Spec::DEV, "x")).is_err());
        // The same folder on a server is another project.
        let key = |host| crate::workbench::project::key(std::path::Path::new("/p"), host);
        assert_ne!(key(None), key(Some("box")));
    }

    #[core::prelude::v1::test]
    fn two_windows_do_not_overwrite_each_other() {
        let d = std::env::temp_dir().join(format!("sennit-test-pane-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (
            Db::open(&d.join("app.db")).unwrap(),
            Db::open(&d.join("app.db")).unwrap(),
        );
        let (mut in_a, mut in_b) = (Programs::default(), Programs::default());
        let add = |db: &Db, s: Saved| {
            change_list(db, &[], |l| saved::add(l, s).map_err(|e| e.to_string()))
        };
        let tutor = by_hand("tutor", "tutor");
        add(&a, tutor.clone()).unwrap();
        in_b.read(&b).unwrap();
        // Both add one, without looking at the other.
        add(&a, by_hand("map", "map")).unwrap();
        add(&b, by_hand("chart", "chart")).unwrap();
        in_a.read(&a).unwrap();
        let names: Vec<_> = in_a.list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["tutor", "map", "chart"]);

        // The user agrees to another command in one window. The old one is not approved in the
        // other any more, and cannot be put back from there.
        let command = vec!["tutor".to_string(), "--all".into()];
        let new = Saved {
            source: Source::Command(command.clone()),
            approved: Some(command.clone()),
            ..tutor.clone()
        };
        assert_eq!(
            change_list(&a, &[], |l| saved::change(l, &tutor, new)),
            Ok(true)
        );
        in_b.read(&b).unwrap();
        let now = in_b.find("tutor").unwrap();
        assert!(now.is_approved(&command) && !now.is_approved(&["tutor".into()]));
        let old = change_list(&b, &[], |l| saved::change(l, &tutor, tutor.clone()));
        assert!(old.is_err());
        in_a.read(&a).unwrap();
        assert!(in_a.find("tutor").unwrap().is_approved(&command));

        // A removed one does not come back with a change that was begun before.
        change_list(&a, &[], |l| {
            l.retain(|s| s.name != "map");
            Ok(())
        })
        .unwrap();
        let map = by_hand("map", "map");
        assert!(change_list(&b, &[], |l| saved::change(l, &map, map.clone())).is_err());
        in_b.read(&b).unwrap();
        assert!(in_b.find("map").is_none());
        drop((a, b));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[core::prelude::v1::test]
    fn names_from_titles_are_free_and_allowed() {
        let mut list = vec![];
        for (title, name) in [
            ("ML tutor!", "ml-tutor"),
            ("ml  Tutor", "ml-tutor-2"),
            ("数", "program"),
        ] {
            let got = name_for(title, &list, |_| false);
            assert_eq!(got, name);
            saved::add(&mut list, by_hand(&got, "a")).unwrap();
        }
        assert_eq!(name_for("x", &list, |n| n == "x"), "x-2");
        let long = name_for(&"a".repeat(80), &list, |_| false);
        assert!(::panes::manifest::check_name(&format!("{long}-10")).is_ok());
    }
}
