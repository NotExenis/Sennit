//! Claude opens a program in the pane during its reply. The user is asked in the chat, unless they
//! agreed to the command before, nothing else has to make room and it gets no new folder. Claude waits
//! until the program is ready and then has its tools.
use super::super::chat::Approval;
use super::super::Workbench;
use super::card::{changed_elsewhere, name_for};
use super::command::{command_now, shown_command};
use super::servers::{other_servers, server_rule};
use super::{folders, made, rights, Spec};
use crate::shape::Corners as _;
use crate::widgets::banner;
use ::panes::manifest::{hidden, server_name};
use ::panes::{lock, Saved, Source};
use agents::mcp::McpServer;
use agents::{
    Answer, NewPane, PaneCall, PaneProgram, PaneWish, Question, RunRequest, PANES_SERVER,
};
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::Duration;
use store::Provider;

/// How much of its output Claude gets when a program ended.
const LAST_LINES: usize = 20;
/// How often to look whether a program is ready.
const LOOK: Duration = Duration::from_millis(100);

/// A program Claude wants to open, for the question to the user.
struct Wish {
    program: Saved,
    /// Exactly this command is saved and started.
    command: Vec<String>,
    /// The title of the program that ends for it.
    ends: Option<String>,
    /// Claude wrote it, and its files are written after the yes.
    new: Option<NewPane>,
    /// What it is to read from now on, by the names it has for them.
    folders: Vec<(String, PathBuf)>,
}

impl Wish {
    fn is_new(&self) -> bool {
        !self.program.is_approved(&self.command)
    }
}

/// What is going on in one run of Claude.
#[derive(Default)]
pub(crate) struct Openings {
    /// The names of the programs it was told about.
    offered: Vec<String>,
    /// The folders of those it wrote, for a chat on a server: its tools reach only these here.
    folders: crate::server_host::PaneFolders,
    /// The names of all servers Claude knows, which no program may take.
    servers: Vec<String>,
    /// What Claude wrote and the user answered, with the name it got.
    made: Vec<(NewPane, String)>,
    /// Questions that nobody has seen yet, by their ids.
    looking: Vec<String>,
    /// What the questions are about, by their ids.
    wishes: HashMap<String, Wish>,
    /// By name: the command that may start now, or why it may not.
    agreed: HashMap<String, Result<Vec<String>, String>>,
    /// Calls for which the CLI is being given the tools, by their ids.
    giving: HashMap<String, (PaneCall, McpServer)>,
    /// The names of programs that got a folder. They have it once they are started again.
    richer: Vec<String>,
    tasks: Vec<Task<()>>,
}

impl Openings {
    pub(crate) fn new(folders: crate::server_host::PaneFolders) -> Self {
        Self {
            folders,
            ..Self::default()
        }
    }

    /// Lets the tools of a chat on a server change the files of these programs.
    fn give_files(&self, programs: impl IntoIterator<Item = (String, PathBuf)>) {
        let mut all = self.folders.lock().unwrap_or_else(PoisonError::into_inner);
        all.extend(programs);
    }

    /// A question needs no answer any more.
    pub(crate) fn forget(&mut self, question: &str) {
        self.looking.retain(|id| id != question);
        self.wishes.remove(question);
    }
}

/// How far a program is that was started for Claude.
enum State {
    Starting,
    /// With its server, if it has tools.
    Ready(Option<McpServer>),
    Gone(String),
}

/// The programs that can be offered. A server that is there already must not be taken for one of
/// ours: Claude goes by the names. `None`: not even our own server can be there.
fn offered(
    list: &[Saved],
    servers: &[String],
    project: Option<&str>,
    on_server: bool,
) -> Option<Vec<PaneProgram>> {
    if taken(servers, PANES_SERVER) {
        return None;
    }
    let here = |s: &&Saved| s.project.is_none() || s.project.as_deref() == project;
    let programs = list
        .iter()
        .filter(here)
        .filter(|s| !taken(servers, &server_name(&s.name)))
        .map(|s| PaneProgram {
            name: s.name.clone(),
            title: s.title.clone(),
            code: made::folder(s).map(|f| code_path(&s.name, f, on_server)),
        });
    Some(programs.collect())
}

/// The path Claude uses for the code of a program it wrote.
fn code_path(name: &str, folder: &Path, on_server: bool) -> String {
    if on_server {
        format!("{}{name}/{}", agents::server::PANE_PATH, made::MAIN)
    } else {
        made::main_file(folder)
    }
}

fn taken(servers: &[String], name: &str) -> bool {
    servers.iter().any(|s| s.eq_ignore_ascii_case(name))
}

/// Why a program ended, with the end of its output: often Claude can fix what is wrong.
fn with_output<'a>(why: &str, log: impl ExactSizeIterator<Item = &'a String>) -> String {
    if log.len() == 0 {
        return why.to_owned();
    }
    let skip = log.len().saturating_sub(LAST_LINES);
    let lines: Vec<&str> = log.skip(skip).map(String::as_str).collect();
    format!("{why}\nThe end of its output:\n{}", lines.join("\n"))
}

impl Workbench {
    /// Tells a run that is about to start which programs it can open.
    pub(crate) async fn offer_panes(
        this: &WeakEntity<Self>,
        chat_id: i64,
        provider: Provider,
        req: &mut RunRequest,
        cx: &mut AsyncWindowContext,
    ) {
        if req.mode.only_reads() {
            return;
        }
        let Some(cwd) = req.cwd.clone() else {
            return;
        };
        let found = this.update(cx, |this, _| {
            if !this.panes_fit(chat_id, provider, &cwd) {
                return None;
            }
            let found = this.ext.panes.clone();
            this.panes.programs.read(&this.db).ok()?;
            let own = this.mcp.servers.iter().map(|s| s.name.clone());
            let list = this.panes.programs.list.clone();
            Some((list, own.collect::<Vec<_>>(), this.project(), found))
        });
        let Some((list, mut servers, project, extensions)) = found.ok().flatten() else {
            return;
        };
        let on_server = this
            .update(cx, |this, _| this.on_server(Some(chat_id), provider))
            .is_ok_and(|s| s.is_some());
        let args = req.extra_args.clone();
        servers.extend(
            cx.background_spawn(async move { other_servers(&cwd, &args) })
                .await,
        );
        let programs = offered(&list, &servers, project.as_deref(), on_server);
        req.panes = programs.and_then(|p| extensions.offer(p));
        let Some(offer) = &req.panes else {
            return;
        };
        let names: Vec<_> = offer.programs.iter().map(|p| p.name.clone()).collect();
        // The yes to a program Claude wrote was also one to changing it.
        let agreed = list
            .iter()
            .filter(|s| s.approved.is_some() && names.contains(&s.name));
        let agreed: Vec<_> = agreed
            .filter_map(|s| Some((s.name.clone(), made::folder(s)?.to_path_buf())))
            .collect();
        if !on_server {
            let rules = agreed
                .iter()
                .flat_map(|(_, folder)| made::file_rules(folder));
            req.allowed_tools.extend(rules);
        }
        this.update(cx, |this, _| {
            if let Some(run) = this.runs.get_mut(&chat_id) {
                run.panes.offered = names;
                if on_server {
                    run.panes.give_files(agreed);
                }
                run.panes.servers = servers;
            }
        })
        .ok();
    }

    /// Claude asks whether it may open a program: looks what that would run now.
    pub(crate) fn claude_wants_pane(
        &mut self,
        chat_id: i64,
        q: Question,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let read = self.panes.programs.read(&self.db);
        let (name, folders) = match q.pane() {
            Some(PaneWish::Create(new)) => {
                self.claude_wrote_pane(chat_id, q, new, read, window, cx);
                return;
            }
            Some(PaneWish::Open { name, folders }) => (name, folders),
            None => return,
        };
        let program = self.panes.programs.find(&name).cloned();
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        let program = program.filter(|_| run.panes.offered.contains(&name));
        let program = read.and(program.ok_or("There is no program of that name.".to_string()));
        run.panes.looking.push(q.id.clone());
        let task = cx.spawn_in(window, async move |this, cx| {
            let wish = match program {
                Ok(program) => {
                    let source = program.source.clone();
                    let asked = program.clone();
                    let looked = cx.background_spawn(async move {
                        let command = command_now(&source)?;
                        Ok((command, folders::suggested(&asked, folders)?))
                    });
                    looked.await.map(|(command, folders)| Wish {
                        program,
                        command,
                        ends: None,
                        new: None,
                        folders,
                    })
                }
                Err(e) => Err(e),
            };
            this.update_in(cx, |this, window, cx| {
                this.pane_wish(chat_id, name, q, wish, window, cx)
            })
            .ok();
        });
        run.panes.tasks.push(task);
    }

    /// Claude wrote a program: always a question. Nothing is written yet.
    fn claude_wrote_pane(
        &mut self,
        chat_id: i64,
        q: Question,
        new: NewPane,
        read: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = self.project();
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        // Two questions can wait at the same time.
        let waiting = |n: &str| {
            let mut wishes = run.panes.wishes.values();
            wishes.any(|w| w.program.name == n)
        };
        let name = name_for(&new.title, &self.panes.programs.list, |n| {
            taken(&run.panes.servers, &server_name(n)) || made::left_behind(n) || waiting(n)
        });
        let plan = read.and_then(|()| made::plan(&name, &new.title, &new.code, project));
        let wish = plan.map(|(program, command)| Wish {
            program,
            command,
            ends: None,
            new: Some(new),
            folders: Vec::new(),
        });
        run.panes.looking.push(q.id.clone());
        self.pane_wish(chat_id, name, q, wish, window, cx);
    }

    /// Asks the user, if that is needed.
    fn pane_wish(
        &mut self,
        chat_id: i64,
        name: String,
        q: Question,
        wish: Result<Wish, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let other = self.panes.running.as_ref();
        let other = other.filter(|r| r.spec.name != name && !r.ended() && !r.stopping);
        let ends = other.map(|r| r.spec.title.clone());
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        let Some(at) = run.panes.looking.iter().position(|id| *id == q.id) else {
            return;
        };
        run.panes.looking.remove(at);
        let agreed = match wish {
            Ok(wish) if wish.is_new() || ends.is_some() || !wish.folders.is_empty() => {
                run.panes.wishes.insert(q.id.clone(), Wish { ends, ..wish });
                if let Some(news) = self.ask_user(chat_id, q, window, cx) {
                    self.notify_away(chat_id, news, window, cx);
                }
                cx.notify();
                return;
            }
            Ok(wish) => Ok(wish.command),
            // The call goes through, so that Claude hears why nothing opened.
            Err(e) => Err(e),
        };
        self.let_claude_open(chat_id, &q, name, agreed);
    }

    /// Lets the call go on, with what the user allowed for the tools of the program.
    fn let_claude_open(
        &mut self,
        chat_id: i64,
        q: &Question,
        name: String,
        agreed: Result<Vec<String>, String>,
    ) -> bool {
        let on_server = self.works_on_server(chat_id);
        let mut rules = agreed.as_ref().map_or_else(
            |_| Vec::new(),
            |command| self.pane_rules_of(&name, command.clone()),
        );
        let new = match q.pane() {
            Some(PaneWish::Create(new)) => Some(new),
            _ => None,
        };
        if new.is_some() && agreed.is_ok() {
            let folder = self.panes.programs.find(&name).and_then(made::folder);
            if on_server {
                let folder = folder.map(|f| (name.clone(), f.to_path_buf()));
                if let Some(run) = self.runs.get(&chat_id) {
                    run.panes.give_files(folder);
                }
            } else {
                rules.extend(folder.into_iter().flat_map(made::file_rules));
            }
        }
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return false;
        };
        if let Some(new) = new {
            run.panes.offered.push(name.clone());
            run.panes.made.push((new, name.clone()));
        }
        run.panes.agreed.insert(name, agreed);
        let input = run.input.as_ref();
        input.is_some_and(|i| i.answer(q, &Answer::Allow { rules }))
    }

    /// The user said yes in the chat. False if this was no question about a pane.
    pub(crate) fn agree_to_pane(&mut self, chat_id: i64, q: &Question) -> Option<bool> {
        let run = self.runs.get_mut(&chat_id)?;
        let wish = run.panes.wishes.remove(&q.id)?;
        let account = run.account.clone();
        let name = wish.program.name.clone();
        // The user may have agreed in the pane or another window meanwhile.
        let _ = self.panes.programs.read(&self.db);
        let now = self.panes.programs.find(&name);
        let richer = (!wish.folders.is_empty()).then(|| name.clone());
        let saved = if !now.is_some_and(|s| s.is_approved(&wish.command)) {
            let mut program = wish.program.clone();
            program.approved = Some(wish.command.clone());
            match &wish.new {
                // Exactly what was shown.
                Some(new) => (self.ext.panes.helper())
                    .and_then(|helper| made::write(&program, &new.code, &helper))
                    .and_then(|()| self.keep_program(program, None)),
                None => self.keep_program(program, Some(&wish.program)),
            }
        } else {
            Ok(())
        };
        let saved = match wish.folders.is_empty() {
            true => saved,
            false => saved.and_then(|()| self.give_folders(&name, wish.folders)),
        };
        let sent = self.let_claude_open(chat_id, q, name, saved.map(|()| wish.command));
        // The new permission is no reason to start a run of its own for the next message.
        let setup = self.run_setup(chat_id, &account);
        if let Some(run) = self.runs.get_mut(&chat_id) {
            run.setup = setup;
            run.panes.richer.extend(richer);
        }
        Some(sent)
    }

    /// Claude calls the tool: starts the program and waits for it.
    pub(crate) fn claude_opens_pane(
        &mut self,
        chat_id: i64,
        mut call: PaneCall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        if let Some(new) = &call.new {
            // By everything it was called with: only what the user saw has a name.
            let made = run.panes.made.iter().position(|(m, _)| m == new);
            call.name = made.map_or_else(String::new, |i| run.panes.made.remove(i).1);
        }
        if run.panes.richer.contains(&call.name) {
            run.panes.richer.retain(|n| *n != call.name);
            call.restart = true;
        }
        // A rule of the project can let the call through without a question.
        let agreed = run.panes.agreed.remove(&call.name);
        let agreed = agreed.unwrap_or_else(|| Err("The user was not asked about this.".into()));
        let opened =
            agreed.and_then(|command| self.open_for_claude(chat_id, &call, command, window, cx));
        if let Err(why) = opened {
            self.answer_opening(chat_id, &call, Err(&format!("Nothing was opened. {why}")));
            return;
        }
        let task = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(LOOK).await;
            let state = this.update(cx, |this, _| this.opening_state(chat_id, &call.name));
            let Ok(state) = state else {
                return;
            };
            if matches!(state, State::Starting) {
                continue;
            }
            this.update(cx, |this, _| this.opening_ended(chat_id, call, state))
                .ok();
            return;
        });
        if let Some(run) = self.runs.get_mut(&chat_id) {
            run.panes.tasks.push(task);
        }
    }

    fn open_for_claude(
        &mut self,
        chat_id: i64,
        call: &PaneCall,
        command: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let name = call.name.as_str();
        let run = self.runs.get(&chat_id).ok_or("The reply is over.")?;
        if !self.panes_fit(chat_id, run.account.provider, &run.cwd) {
            return Err("The project of this chat is not open any more.".into());
        }
        self.panes.programs.read(&self.db)?;
        let program = self.panes.programs.find(name).cloned();
        let program = program.filter(|s| s.is_approved(&command));
        let program = program.ok_or_else(|| changed_elsewhere(name))?;
        let running = self.panes.running.as_ref();
        // An old chat does not know `restart`: Claude keeps the tools as they were when it began.
        let same = running.is_some_and(|r| r.spec.command == command && r.reload.is_none());
        self.panes.shown = true;
        if call.restart || !(same && self.program_runs(name)) {
            // A narrow window has room for one of the two, and the user is in the chat.
            let over = self.panes.area.over;
            self.panes.programs.forget_start();
            self.start_program(&program, command, window, cx);
            self.panes.area.over = over;
        }
        cx.notify();
        Ok(())
    }

    fn opening_state(&self, chat_id: i64, name: &str) -> State {
        let waits = self.panes.next.as_ref().is_some_and(|s| s.name == name);
        if waits {
            return State::Starting;
        }
        let gone = |why: &str| State::Gone(why.to_owned());
        let (Some(r), Some(run)) = (&self.panes.running, self.runs.get(&chat_id)) else {
            return gone(
                self.panes
                    .programs
                    .problem()
                    .unwrap_or("The pane was closed."),
            );
        };
        if r.spec.name != name {
            return gone("Another program was opened in the pane.");
        }
        if r.stopping || r.ended() {
            return State::Gone(with_output(&r.note, r.log.iter()));
        }
        if !r.ready || r.program.is_none() {
            return State::Starting;
        }
        State::Ready(self.pane_server_for(chat_id, run.account.provider, &run.cwd))
    }

    fn opening_ended(&mut self, chat_id: i64, call: PaneCall, state: State) {
        match state {
            State::Starting => {}
            State::Ready(Some(server)) => {
                let Some(run) = self.runs.get_mut(&chat_id) else {
                    return;
                };
                let input = run.input.as_ref();
                if input.is_some_and(|i| i.give_servers(&call, std::slice::from_ref(&server))) {
                    run.panes.giving.insert(call.id.clone(), (call, server));
                }
            }
            State::Ready(None) => {
                let text = "It is open, but it has no tools for you.";
                self.answer_opening(chat_id, &call, Ok(text));
            }
            State::Gone(why) => {
                let text = format!("The program is not open. {why}");
                self.answer_opening(chat_id, &call, Err(&text));
            }
        }
    }

    /// The CLI has the tools now, or says why not.
    pub(crate) fn claude_got_servers(&mut self, chat_id: i64, id: &str, problem: Option<String>) {
        let Some(run) = self.runs.get_mut(&chat_id) else {
            return;
        };
        let Some((call, server)) = run.panes.giving.remove(id) else {
            return;
        };
        let (provider, cwd) = (run.account.provider, run.cwd.clone());
        let problem = problem.or_else(|| {
            // It may have been stopped meanwhile.
            let now = self.pane_server_for(chat_id, provider, &cwd);
            (now.as_ref() != Some(&server)).then(|| "It was closed.".into())
        });
        if let Some(why) = problem {
            let text = format!("You do not have the tools of the program. {why}");
            self.answer_opening(chat_id, &call, Err(&text));
            return;
        }
        let text = format!(
            "It is open beside the chat. Its tools are the ones that start with {}__, and you can use them now.",
            server_rule(&call.name)
        );
        self.panes.given.insert(chat_id, server);
        self.answer_opening(chat_id, &call, Ok(&text));
    }

    /// Whether the run in this chat works on a server.
    fn works_on_server(&self, chat_id: i64) -> bool {
        let run = self.runs.get(&chat_id);
        run.is_some_and(|r| self.on_server(Some(chat_id), r.account.provider).is_some())
    }

    fn answer_opening(&self, chat_id: i64, call: &PaneCall, result: Result<&str, &str>) {
        let run = self.runs.get(&chat_id);
        let Some(input) = run.and_then(|r| r.input.as_ref()) else {
            return;
        };
        let program = self.panes.programs.find(&call.name);
        let Some(folder) = program.and_then(made::folder) else {
            input.answer_pane(call, result);
            return;
        };
        let code = code_path(&call.name, folder, self.works_on_server(chat_id));
        // Also when it did not start: then it is there to be fixed.
        let more = |text: &str| {
            format!(
                "{text}\nIts name is {}. You wrote its code: {}. A program that uses `st` loads changes of that file by itself; for others call `open` with this name and `restart`.",
                call.name, code
            )
        };
        let result = result.map(more).map_err(more);
        input.answer_pane(call, result.as_deref().map_err(String::as_str));
    }

    /// What was allowed for the tools of a program with this command.
    fn pane_rules_of(&self, name: &str, command: Vec<String>) -> Vec<String> {
        let spec = Spec {
            name: name.into(),
            title: String::new(),
            source: Source::Command(Vec::new()),
            command,
        };
        self.saved_pane_rules(&spec)
    }

    /// The question in the chat, if this one is about a pane.
    pub(crate) fn pane_question_bar(
        &self,
        q: &Question,
        openings: &Openings,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let wish = openings.wishes.get(&q.id)?;
        let theme = cx.theme().clone();
        let title = &wish.program.title;
        let title = match &wish.new {
            Some(_) => format!("Claude wrote “{title}” for the pane. Open it?"),
            None if wish.is_new() || wish.folders.is_empty() => {
                format!("Claude wants to open “{title}”. Allow it?")
            }
            None => format!("Let “{title}” read this?"),
        };
        let folders = (!wish.folders.is_empty()).then(|| {
            let line = |(id, folder): &(String, PathBuf)| {
                div()
                    .min_w_0()
                    .text_color(theme.foreground)
                    .child(format!("{id}: {}", folder.display()))
            };
            let what = if lock::LIMITS_FILES {
                "It can read everything in there, change nothing and has no internet."
            } else {
                "It has no internet."
            };
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .children(wish.folders.iter().map(line))
                .child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "{what} It is remembered. You can take it away under Settings > Panes."
                        )),
                )
        });
        let new = wish.new.as_ref().map(|new| {
            let purpose: String = new
                .purpose
                .chars()
                .filter(|c| !hidden(*c))
                .take(300)
                .collect();
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .children(
                    (!purpose.trim().is_empty())
                        .then(|| div().min_w_0().text_color(theme.foreground).child(purpose)),
                )
                .child(
                    div()
                        .id("pane-code")
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .p_2()
                        .corners_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.background)
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .text_color(theme.foreground)
                        .children(new.code.lines().map(|line| {
                            let line = if line.is_empty() { " " } else { line };
                            div().min_w_0().child(line.to_owned())
                        })),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("Runs {}", shown_command(&wish.command))),
                )
                .child(rights())
                .child("Claude can change it, run it again and use its tools later without asking.")
        });
        let ends = wish.ends.as_ref();
        let ends = ends.map(|t| format!("This ends “{t}”, which is in the pane now."));
        let details = (wish.is_new() && wish.new.is_none()).then(|| {
            let before = wish.program.approved.as_ref();
            self.command_details(&wish.program, &wish.command, before, &theme)
        });
        let answer = |id: &'static str, label: &'static str, choice, cx: &mut Context<Self>| {
            Button::new(id)
                .xsmall()
                .label(label)
                .on_click(cx.listener(move |this, _, w, cx| this.answer_question(choice, w, cx)))
        };
        let allow = match wish.is_new() || ends.is_some() || wish.folders.is_empty() {
            true => "Allow and open",
            false => "Allow",
        };
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap_1p5()
            .child(answer("pane-open", allow, Approval::Once, cx).primary())
            .child(answer("pane-no", "No", Approval::Deny, cx).danger());
        Some(
            banner(title, theme.warning)
                .flex()
                .flex_col()
                .gap_1p5()
                .children(new)
                .children(details)
                .children(folders)
                .children(ends)
                .child(buttons)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_program_is_not_offered_when_its_name_is_taken() {
        let program = |name: &str| Saved {
            name: name.into(),
            title: name.to_uppercase(),
            source: Source::Command(vec![name.into()]),
            on: false,
            approved: None,
            project: None,
            folders: Default::default(),
        };
        let list = [program("lab"), program("tutor")];
        let names = |servers: &[&str]| {
            let servers: Vec<_> = servers.iter().map(|s| s.to_string()).collect();
            let got = offered(&list, &servers, Some("here"), false)?
                .into_iter()
                .map(|p| p.name);
            Some(got.collect::<Vec<_>>())
        };
        let some = |names: &[&str]| Some(names.iter().map(|n| n.to_string()).collect::<Vec<_>>());
        assert_eq!(names(&["other"]), some(&["lab", "tutor"]));
        assert_eq!(names(&["Pane-Lab"]), some(&["tutor"]));
        // A server with the name of ours would get the calls.
        assert_eq!(names(&["sennit-panes"]), None);

        let mut written = program("cases");
        written.project = Some("here".into());
        let there = |project| {
            offered(std::slice::from_ref(&written), &[], project, false)
                .unwrap()
                .len()
        };
        assert_eq!(
            (there(Some("here")), there(Some("other")), there(None)),
            (1, 0, 0)
        );
    }

    #[core::prelude::v1::test]
    fn claude_sees_the_end_of_the_output() {
        let log: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
        let text = with_output("It ended.", log.iter());
        assert!(text.starts_with("It ended.\n"));
        assert!(text.contains("line 10\n") && text.ends_with("line 29"));
        assert!(!text.contains("line 9\n"));
        assert_eq!(with_output("It ended.", [].iter()), "It ended.");
    }

    #[core::prelude::v1::test]
    fn another_command_is_asked_about_again() {
        let mut wish = Wish {
            program: Saved {
                name: "lab".into(),
                title: "Lab".into(),
                source: Source::Command(vec!["lab".into()]),
                on: false,
                approved: None,
                project: None,
                folders: Default::default(),
            },
            command: vec!["lab".into()],
            ends: None,
            new: None,
            folders: Vec::new(),
        };
        assert!(wish.is_new());
        wish.program.approved = Some(vec!["lab".into()]);
        assert!(!wish.is_new());
        wish.command.push("--other".into());
        assert!(wish.is_new());
    }
}
