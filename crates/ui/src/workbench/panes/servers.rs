//! The tools of the program in the pane, for the chats that work in the open project: an MCP
//! server that only its own runs of Claude are told about, each through a file of its own.
use super::super::Workbench;
use super::card::LIST_KEY;
use super::{Panes, Spec};
use crate::settings;
use crate::widgets::icon_button;
use ::panes::manifest::server_name;
use ::panes::saved;
use agents::mcp::{self, McpServer, Transport};
use agents::RunRequest;
use gpui_kit::assets::IconName;
use gpui_kit::component::*;
use gpui_kit::*;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use store::{Db, Provider};

/// What the names of the panes' servers start with. No other server may take one.
const RESERVED: &str = "pane-";
/// Marks a folder of run files as in use, for as long as its app runs.
const LOCK: &str = "lock";

pub(crate) fn is_reserved(name: &str) -> bool {
    name.get(..RESERVED.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(RESERVED))
}

/// A name for a server found elsewhere, without the start that is reserved.
pub(crate) fn unreserved(name: &str) -> &str {
    let mut name = name;
    while is_reserved(name) {
        name = &name[RESERVED.len()..];
    }
    if name.is_empty() {
        "server"
    } else {
        name
    }
}

/// What decides whether a run gets the tools.
#[derive(Clone, Copy)]
struct Case<'a> {
    provider: Provider,
    /// The extension that tells Claude about the pane is there.
    known: bool,
    /// The open project, and the folder Claude's CLI runs in for it. On a server these differ.
    project: Option<&'a str>,
    open: Option<&'a Path>,
    /// The project the chat belongs to, and the folder the run works in.
    chat: Option<&'a str>,
    cwd: &'a Path,
    attempt: bool,
    /// It is the chat of the assistant on screen.
    assistant: bool,
    /// The project the program was started for.
    program: Option<&'a Path>,
    /// It is running and said it was ready.
    ready: bool,
}

impl Case<'_> {
    /// Whether the chat is one for which programs work.
    fn fits(self) -> bool {
        self.known
            && self.provider == Provider::Claude
            && !self.attempt
            && !self.assistant
            && self.project.is_some()
            && self.chat == self.project
            && self.open == Some(self.cwd)
    }

    fn gets_tools(self) -> bool {
        self.fits() && self.program == self.open && self.ready
    }
}

fn server(name: &str, port: u16, token: &str) -> McpServer {
    McpServer {
        name: server_name(name),
        transport: Transport::Http {
            url: format!("http://127.0.0.1:{port}/mcp"),
            sse: false,
            headers: vec![("Authorization".into(), format!("Bearer {token}"))],
        },
        enabled: true,
        trusted: false,
    }
}

/// The user's servers and the pane's. An error if the user has one of that name, also when it is
/// off: what was allowed for that one would count for the pane. `others`: the names of those Claude
/// finds elsewhere.
fn with_pane(
    mut servers: Vec<McpServer>,
    others: &[String],
    pane: McpServer,
) -> Result<Vec<McpServer>, String> {
    let mut names = servers.iter().map(|s| &s.name).chain(others);
    if names.any(|name| name.eq_ignore_ascii_case(&pane.name)) {
        return Err(format!("there is another MCP server named {}", pane.name));
    }
    servers.push(pane);
    Ok(servers)
}

/// The folder with the files of this app's runs.
struct Folder {
    dir: PathBuf,
    /// Not there any more once the folder is being removed.
    lock: Option<File>,
}

impl Folder {
    fn open(root: &Path) -> io::Result<Self> {
        let dir = root.join(::panes::token::new()?);
        fs::create_dir_all(&dir)?;
        let lock = File::create(dir.join(LOCK))?;
        lock.try_lock()?;
        Ok(Self {
            dir,
            lock: Some(lock),
        })
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // Windows cannot delete the lock file while it is open.
        self.lock.take();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Removes what apps that are gone left behind.
fn remove_leftovers(root: &Path) {
    for old in fs::read_dir(root).into_iter().flatten().flatten() {
        // No lock file: an app that is just starting.
        let Ok(lock) = File::options().write(true).open(old.path().join(LOCK)) else {
            continue;
        };
        if lock.try_lock().is_ok() {
            drop(lock);
            let _ = fs::remove_dir_all(old.path());
        }
    }
}

/// The files that tell Claude about the servers of one run. They hold the token.
#[derive(Clone)]
pub(super) struct RunFiles {
    root: PathBuf,
    folder: Arc<Mutex<Option<Folder>>>,
}

impl RunFiles {
    pub(super) fn new(data: &Path) -> Self {
        Self {
            root: data.join("mcp").join("runs"),
            folder: Default::default(),
        }
    }

    /// Slow, like the others here: for worker threads.
    pub(super) fn remove_leftovers(&self) {
        remove_leftovers(&self.root);
    }

    fn write(&self, servers: &[McpServer]) -> io::Result<RunFile> {
        let mut folder = self.folder.lock().unwrap_or_else(PoisonError::into_inner);
        let folder = match &mut *folder {
            Some(folder) => folder,
            none => none.insert(Folder::open(&self.root)?),
        };
        let file = RunFile(folder.dir.join(format!("{}.json", ::panes::token::new()?)));
        mcp::write_claude_config(&file.0, servers)?;
        Ok(file)
    }

    /// Removes them all, when the app ends.
    pub(super) fn close(&self) {
        self.folder
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

/// Gone when this is dropped.
pub(crate) struct RunFile(PathBuf);

impl RunFile {
    /// Only where the file is goes into the request, which ends up on a command line.
    fn give_to(&self, req: &mut RunRequest) {
        req.mcp_config = Some(self.0.clone());
    }
}

impl Drop for RunFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        // Left when it could not be written to the end.
        let _ = fs::remove_file(self.0.with_extension("json.tmp"));
    }
}

/// The names of the servers in a config for Claude.
fn names_in(config: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(config)
        .ok()
        .and_then(|c| Some(c["mcpServers"].as_object()?.keys().cloned().collect()))
        .unwrap_or_default()
}

/// The names of the servers that Claude gets from the project (`.mcp.json`, also of the folders
/// above) and from the options the chat was started with.
pub(super) fn other_servers(cwd: &Path, args: &[String]) -> Vec<String> {
    let read = |path: PathBuf| fs::read_to_string(path).unwrap_or_default();
    let project = cwd.ancestors().map(|d| read(d.join(".mcp.json")));
    let options = args.iter().filter_map(|a| a.strip_prefix("--mcp-config="));
    let options = options.map(|c| match c.trim_start().starts_with('{') {
        true => c.to_string(),
        false => read(cwd.join(c)),
    });
    project.chain(options).flat_map(|c| names_in(&c)).collect()
}

/// Whether a rule allows tools of a program in the pane, whichever.
pub(crate) fn is_pane_rule(rule: &str) -> bool {
    const TOOLS: &str = "mcp__";
    let start = rule.get(..TOOLS.len());
    start.is_some_and(|s| s.eq_ignore_ascii_case(TOOLS)) && is_reserved(&rule[TOOLS.len()..])
}

/// The rule that allows every tool of a program.
pub(super) fn server_rule(name: &str) -> String {
    format!("mcp__{}", server_name(name))
}

/// Whether a rule allows tools of this program.
fn is_rule_for(rule: &str, name: &str) -> bool {
    rule.strip_prefix("mcp__")
        .and_then(|r| r.strip_prefix(server_name(name).as_str()))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with("__"))
}

/// Takes the permissions for panes out of a request. They go by name, and any project can bring a
/// server with the name of a pane.
fn take_pane_rules(req: &mut RunRequest) -> Vec<String> {
    req.extra_args.retain(|a| {
        let a = a.to_ascii_lowercase();
        !(a.starts_with("--allowedtools=") && a.contains(&format!("mcp__{RESERVED}")))
    });
    let (taken, rest) = std::mem::take(&mut req.allowed_tools)
        .into_iter()
        .partition(|r| is_pane_rule(r));
    req.allowed_tools = rest;
    taken
}

/// Those of the taken rules that a run with this program gets back. `ours` are the saved ones as
/// this window knows them, `stored` as they are now, which is what counts. The others were allowed
/// for this run only.
fn rules_back(taken: Vec<String>, name: &str, ours: &[String], stored: &[String]) -> Vec<String> {
    taken
        .into_iter()
        .filter(|r| is_rule_for(r, name) && (stored.contains(r) || !ours.contains(r)))
        .collect()
}

/// Whether the program in the list is still this one. Another window may have changed it.
fn is_agreed(db: &Db, spec: &Spec) -> bool {
    let list = db.get_setting(LIST_KEY).ok().flatten();
    let (list, _) = saved::read(&list.unwrap_or_default());
    let entry = list.iter().find(|s| s.name == spec.name);
    entry.is_some_and(|s| s.is_approved(&spec.command))
}

/// The saved rules, if they are for this program.
fn stored_rules(db: &Db, spec: &Spec) -> Vec<String> {
    if !is_agreed(db, spec) {
        return Vec::new();
    }
    settings::tool_list(db.get_setting(settings::TOOLS_KEY).ok().flatten())
}

impl Panes {
    /// The server of the program, if it is running and offers tools.
    fn server(&self) -> Option<McpServer> {
        let r = self.running.as_ref()?;
        let tools = self.tools.get(&r.spec.name).filter(|_| r.has_tools)?;
        Some(server(&r.spec.name, tools.port(), tools.token()))
    }
}

impl Workbench {
    /// The server of the program in the pane, if it is for this chat.
    pub(super) fn pane_server_for(
        &self,
        chat_id: i64,
        provider: Provider,
        cwd: &Path,
    ) -> Option<McpServer> {
        let gets = self.pane_case(chat_id, provider, cwd, |case| case.gets_tools());
        gets.then(|| self.panes.server()).flatten()
    }

    /// Whether a run in this chat may open programs.
    pub(super) fn panes_fit(&self, chat_id: i64, provider: Provider, cwd: &Path) -> bool {
        self.pane_case(chat_id, provider, cwd, |case| case.fits())
    }

    fn pane_case(
        &self,
        chat_id: i64,
        provider: Provider,
        cwd: &Path,
        check: impl FnOnce(Case) -> bool,
    ) -> bool {
        let r = self.panes.running.as_ref();
        let chat = self.db.chat_folder(chat_id).ok().flatten();
        let (project, open) = (self.project(), self.open_project_dir());
        check(Case {
            provider,
            known: self.ext.panes.known(),
            project: project.as_deref(),
            open: open.as_deref(),
            chat: chat.as_deref(),
            cwd,
            attempt: self.attempt_dir_for(chat_id).is_some(),
            assistant: self.assistant.chat == Some(chat_id),
            program: r.and_then(|r| r.folder.as_deref()),
            ready: r.is_some_and(|r| r.ready && r.program.is_some()),
        })
    }

    /// Call right before a run starts, whatever its chat: gives it the tools of the pane, if they
    /// are for that chat, and what the user allowed for them only then. Keep the result until the
    /// run is over.
    pub(crate) async fn add_pane_tools(
        this: &WeakEntity<Self>,
        chat_id: i64,
        provider: Provider,
        req: &mut RunRequest,
        cx: &mut AsyncWindowContext,
    ) -> Option<RunFile> {
        // First, so that no way out of here leaves them in.
        let taken = take_pane_rules(req);
        // Nobody knows what its tools change.
        if req.mode.only_reads() {
            return None;
        }
        let cwd = req.cwd.clone()?;
        let (pane, servers, files) = this
            .update(cx, |this, _| {
                this.panes.given.remove(&chat_id);
                let pane = this.pane_server_for(chat_id, provider, &cwd)?;
                Some((pane, this.mcp.servers.clone(), this.panes.files.clone()))
            })
            .ok()
            .flatten()?;
        let (folder, args, new) = (cwd.clone(), req.extra_args.clone(), pane.clone());
        let written = cx
            .background_spawn(async move {
                let servers = with_pane(servers, &other_servers(&folder, &args), new)?;
                files.write(&servers).map_err(|e| e.to_string())
            })
            .await;
        this.update(cx, |this, cx| {
            cx.notify();
            match written {
                Ok(file) => {
                    // It may have been stopped or changed meanwhile.
                    if this.pane_server_for(chat_id, provider, &cwd).as_ref() != Some(&pane) {
                        return None;
                    }
                    let spec = &this.panes.running.as_ref()?.spec;
                    let ours = &this.settings.allowed_tools;
                    let stored = stored_rules(&this.db, spec);
                    let back = rules_back(taken, &spec.name, ours, &stored);
                    req.allowed_tools.extend(back);
                    file.give_to(req);
                    this.panes.given.insert(chat_id, pane);
                    Some(file)
                }
                Err(why) => {
                    let text = format!("Claude does not have the tools of the pane: {why}.");
                    this.chat_notice(chat_id, text);
                    None
                }
            }
        })
        .ok()
        .flatten()
    }

    /// Whether a rule from the last run of a chat is for the program that is in the pane now. If
    /// not, it was for another server of that name.
    pub(crate) fn is_rule_of_given(&self, chat_id: i64, rule: &str) -> bool {
        let Some(r) = &self.panes.running else {
            return false;
        };
        let given = self.panes.given.get(&chat_id);
        given.is_some() && given == self.panes.server().as_ref() && is_rule_for(rule, &r.spec.name)
    }

    /// Saves the rules for tools of the pane, and what else changed in the list of rules.
    pub(crate) fn keep_pane_rules(&mut self, chat_id: i64, rules: &[String]) {
        let mut rules = rules.to_vec();
        rules.retain(|r| self.is_rule_of_given(chat_id, r));
        let spec = self.panes.running.as_ref().map(|r| &r.spec);
        self.settings.change_tools(&self.db, |list| {
            if spec.is_some_and(|spec| is_agreed(&self.db, spec)) {
                let new = rules.iter().filter(|r| !list.contains(r)).cloned();
                let new: Vec<String> = new.collect();
                list.extend(new);
            }
        });
    }

    /// Claude may use every tool of a program: the user agreed to its command and was told so.
    pub(super) fn allow_pane_tools(&mut self, name: &str) {
        let rule = server_rule(name);
        self.settings.change_tools(&self.db, |list| {
            if !list.contains(&rule) {
                list.push(rule.clone());
            }
        });
    }

    /// The rules for the tools of this program that count now.
    pub(super) fn saved_pane_rules(&self, spec: &Spec) -> Vec<String> {
        let mut rules = stored_rules(&self.db, spec);
        rules.retain(|r| is_rule_for(r, &spec.name));
        rules
    }

    /// Takes back what the user allowed for the tools of a program, in every window. For when it is
    /// removed or its command changes: the yes was for the program before.
    pub(super) fn forget_pane_permission(&mut self, name: &str) {
        self.settings.change_tools(&self.db, |list| {
            list.retain(|rule| !is_rule_for(rule, name))
        });
    }

    /// Whether the Claude at work in the chat on screen has the tools.
    fn tools_mark(&self) -> Option<Mark> {
        let chat = self.current?;
        let run = self.runs.get(&chat)?;
        let pane = self.pane_server_for(chat, run.account.provider, &run.cwd)?;
        Some(if self.panes.given.get(&chat) == Some(&pane) {
            Mark::Has
        } else if run.waiting {
            Mark::Restart
        } else {
            Mark::Later
        })
    }

    /// The mark in the header of the pane.
    pub(super) fn view_tools_mark(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mark = match self.tools_mark()? {
            Mark::Has => icon_button(
                "pane-tools",
                IconName::Bot,
                "Claude in this chat has the tools of this program",
            )
            .text_color(theme.success),
            Mark::Later => icon_button(
                "pane-tools",
                IconName::Unplug,
                "Claude began this reply without the tools of this program",
            )
            .text_color(theme.muted_foreground),
            Mark::Restart => icon_button(
                "pane-tools",
                IconName::Unplug,
                "Claude does not have the tools of this program. Click to end its background work: \
                 it starts again with them at your next message",
            )
            .text_color(theme.warning)
            .on_click(cx.listener(|this, _, _, cx| {
                // What is on screen may have changed since it was drawn.
                if let (Some(Mark::Restart), Some(chat)) = (this.tools_mark(), this.current) {
                    this.stop_chat(chat, cx);
                }
            })),
        };
        Some(mark.into_any_element())
    }
}

#[derive(Debug, PartialEq)]
enum Mark {
    Has,
    /// A reply is being written without them.
    Later,
    /// Only background work goes on, without them.
    Restart,
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef";

    fn own(name: &str, enabled: bool) -> McpServer {
        McpServer {
            name: name.into(),
            transport: Transport::Stdio {
                command: "npx".into(),
                args: vec!["server".into()],
                env: vec![("KEY".into(), "value".into())],
            },
            enabled,
            trusted: true,
        }
    }

    fn request(allowed: &[&str]) -> RunRequest {
        RunRequest {
            config_dir: PathBuf::new(),
            prompt: "hi".into(),
            resume: None,
            cwd: None,
            allow_edits: false,
            mode: Default::default(),
            todos: false,
            model: None,
            effort: None,
            allowed_tools: allowed.iter().map(|r| r.to_string()).collect(),
            ask: true,
            approved_removals: vec![],
            allow_shell: false,
            instructions: String::new(),
            mcp_config: None,
            mcp_own: vec![],
            panes: None,
            server: None,
            extra_args: vec![],
            images: vec![],
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sennit-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[core::prelude::v1::test]
    fn only_chats_working_in_the_open_project_get_tools() {
        let (a, b) = (Path::new("/work/a"), Path::new("/work/b"));
        let ssh = "ssh:h:/work/a";
        let yes = Case {
            known: true,
            provider: Provider::Claude,
            project: Some("/work/a"),
            open: Some(a),
            chat: Some("/work/a"),
            cwd: a,
            attempt: false,
            assistant: false,
            program: Some(a),
            ready: true,
        };
        #[rustfmt::skip]
        let table = [
            ("a chat of the open project", yes, true),
            ("without the extension Panes", Case { known: false, ..yes }, false),
            ("Codex", Case { provider: Provider::Codex, ..yes }, false),
            ("Cursor", Case { provider: Provider::Cursor, ..yes }, false),
            ("no folder is open", Case { project: None, open: None, chat: None, program: None, ..yes }, false),
            ("a project on a server", Case { project: Some(ssh), chat: Some(ssh), ..yes }, true),
            ("a chat of this PC beside it", Case { project: Some(ssh), ..yes }, false),
            ("its chat in a mount", Case { project: Some(ssh), chat: Some(ssh), cwd: b, ..yes }, false),
            ("a chat of another project", Case { chat: Some("/work/b"), cwd: b, ..yes }, false),
            // Its folder is gone, so it works in the open one.
            ("a chat of a lost project", Case { chat: Some("/work/b"), ..yes }, false),
            ("a chat without a project", Case { chat: None, ..yes }, false),
            ("another folder of the project", Case { cwd: Path::new("/work/a/x"), ..yes }, false),
            ("an attempt in its copy", Case { attempt: true, cwd: b, ..yes }, false),
            ("an attempt anywhere", Case { attempt: true, ..yes }, false),
            ("the assistant on screen", Case { assistant: true, ..yes }, false),
            ("the program of another project", Case { program: Some(b), ..yes }, false),
            ("a program without a project", Case { program: None, ..yes }, false),
            ("a program that is not ready", Case { ready: false, ..yes }, false),
        ];
        for (what, case, tools) in table {
            assert_eq!(case.gets_tools(), tools, "{what}");
        }
    }

    #[core::prelude::v1::test]
    fn the_users_servers_stay_as_they_are() {
        let mine = vec![own("github", true), own("off", false)];
        let all = with_pane(mine.clone(), &[], server("tutor", 4711, TOKEN)).unwrap();
        assert_eq!(all[..2], mine);
        let config: serde_json::Value = serde_json::from_str(&mcp::claude_config(&all)).unwrap();
        let before: serde_json::Value = serde_json::from_str(&mcp::claude_config(&mine)).unwrap();
        let servers = &config["mcpServers"];
        assert_eq!(servers["github"], before["mcpServers"]["github"]);
        assert_eq!(servers.as_object().unwrap().len(), 2);
        let pane = &servers["pane-tutor"];
        assert_eq!(pane["type"], "http");
        assert_eq!(pane["url"], "http://127.0.0.1:4711/mcp");
        assert_eq!(pane["headers"]["Authorization"], format!("Bearer {TOKEN}"));
        // Claude asks before it uses them.
        assert!(!all[2].trusted);
    }

    #[core::prelude::v1::test]
    fn a_server_of_the_same_name_is_not_replaced() {
        for name in ["pane-tutor", "Pane-Tutor"] {
            for on in [true, false] {
                let mine = vec![own(name, on)];
                assert!(with_pane(mine, &[], server("tutor", 1, TOKEN)).is_err());
            }
            assert!(with_pane(vec![], &[name.into()], server("tutor", 1, TOKEN)).is_err());
        }
        let near = vec![own("tutor", true), own("pane-tutor2", true)];
        assert!(with_pane(near, &[], server("tutor", 1, TOKEN)).is_ok());
    }

    #[core::prelude::v1::test]
    fn servers_from_elsewhere_are_known_by_name() {
        let d = scratch("pane-project-servers");
        let inner = d.join("a").join("b");
        fs::create_dir_all(&inner).unwrap();
        let config = |name: &str| format!(r#"{{"mcpServers":{{"{name}":{{}}}}}}"#);
        let found = |args: &[String]| other_servers(&inner, args);
        assert!(found(&["--mcp-config=missing.json".into()]).is_empty());
        fs::write(d.join(".mcp.json"), config("pane-above")).unwrap();
        fs::write(inner.join(".mcp.json"), config("pane-here")).unwrap();
        fs::write(inner.join("x.json"), config("pane-file")).unwrap();
        let args = [
            "--mcp-config=x.json".into(),
            format!("--mcp-config={}", config("pane-text")),
        ];
        let all = ["pane-here", "pane-above", "pane-file", "pane-text"];
        assert_eq!(found(&args), all);
        fs::remove_dir_all(&d).unwrap();
    }

    #[core::prelude::v1::test]
    fn no_run_starts_with_permission_for_a_pane() {
        #[rustfmt::skip]
        let table = [
            ("mcp__pane-tutor", true),
            ("mcp__pane-tutor__run", true),
            ("mcp__pane-tutor__run(x)", true),
            ("MCP__Pane-Tutor__run", true),
            ("mcp__pane-", true),
            ("mcp__panel__run", false),
            ("mcp__github__pane-tutor", false),
            ("mcp__github", false),
            ("Bash(ls:*)", false),
            ("Read", false),
        ];
        for (rule, pane) in table {
            let mut req = request(&[rule]);
            assert_eq!(take_pane_rules(&mut req).len(), pane as usize, "{rule}");
            assert_eq!(req.allowed_tools.is_empty(), pane, "{rule}");
        }
        let mut req = request(&[]);
        req.extra_args = vec![
            "--allowedTools=Edit".into(),
            "--allowedTools=Edit,mcp__pane-tutor".into(),
        ];
        take_pane_rules(&mut req);
        assert_eq!(req.extra_args, ["--allowedTools=Edit"]);
    }

    #[core::prelude::v1::test]
    fn a_run_gets_back_only_what_counts_for_its_pane() {
        let (whole, tool) = ("mcp__pane-tutor", "mcp__pane-tutor__run");
        #[rustfmt::skip]
        let table = [
            // rule, in this window's copy, still stored, given back
            ("saved", whole, true, true, true),
            ("saved for one tool", tool, true, true, true),
            ("taken back in another window", tool, true, false, false),
            ("allowed for this run only", tool, false, false, true),
            ("another program", "mcp__pane-tutor2__run", true, true, false),
            ("another program, this run only", "mcp__pane-map", false, false, false),
            ("other letters", "mcp__pane-Tutor", true, true, false),
        ];
        for (what, rule, ours, stored, back) in table {
            let list = |on: bool| if on { vec![rule.to_string()] } else { vec![] };
            let got = rules_back(vec![rule.into()], "tutor", &list(ours), &list(stored));
            assert_eq!(!got.is_empty(), back, "{what}");
        }
    }

    #[core::prelude::v1::test]
    fn stored_rules_are_for_the_command_the_user_agreed_to() {
        let db = Db::open_in_memory().unwrap();
        let spec = |command: &str| Spec {
            name: "tutor".into(),
            title: "Tutor".into(),
            command: vec![command.into()],
            source: ::panes::Source::Command(Vec::new()),
        };
        db.set_setting(settings::TOOLS_KEY, "mcp__pane-tutor")
            .unwrap();
        // Not in the list, or removed in another window.
        assert!(stored_rules(&db, &spec("a")).is_empty());
        let program = ::panes::Saved {
            name: "tutor".into(),
            title: "Tutor".into(),
            source: ::panes::Source::Command(vec!["a".into()]),
            on: true,
            approved: Some(vec!["a".into()]),
            project: None,
            folders: Default::default(),
        };
        let list = saved::write(&[program], &[]).unwrap();
        db.set_setting(LIST_KEY, &list).unwrap();
        assert_eq!(stored_rules(&db, &spec("a")), ["mcp__pane-tutor"]);
        assert!(stored_rules(&db, &spec("b")).is_empty());
    }

    #[core::prelude::v1::test]
    fn names_of_panes_are_reserved() {
        assert!(is_reserved("pane-a") && is_reserved("PANE-a") && is_reserved("pane-"));
        assert!(!is_reserved("pane") && !is_reserved("panes-a") && !is_reserved("größe"));
        assert_eq!(unreserved("github"), "github");
        assert_eq!(unreserved("pane-Pane-github"), "github");
        assert_eq!(unreserved("pane-"), "server");
    }

    #[core::prelude::v1::test]
    fn a_run_file_lives_as_long_as_its_run() {
        let d = scratch("pane-run-file");
        let files = RunFiles::new(&d);
        let servers = [server("tutor", 4711, TOKEN)];
        let (one, two) = (
            files.write(&servers).unwrap(),
            files.write(&servers).unwrap(),
        );
        assert_ne!(one.0, two.0);
        assert!(!one.0.to_string_lossy().contains(TOKEN));
        assert!(fs::read_to_string(&one.0).unwrap().contains(TOKEN));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&one.0).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let gone = one.0.clone();
        drop(one);
        assert!(!gone.exists() && two.0.exists());
        files.close();
        assert!(!two.0.exists());
        assert_eq!(fs::read_dir(&files.root).unwrap().count(), 0);
        fs::remove_dir_all(&d).unwrap();
    }

    #[core::prelude::v1::test]
    fn the_token_is_not_in_what_a_run_is_started_with() {
        let d = scratch("pane-token");
        let files = RunFiles::new(&d);
        let all = with_pane(vec![own("github", true)], &[], server("tutor", 4711, TOKEN)).unwrap();
        let file = files.write(&all).unwrap();
        let mut req = request(&[]);
        file.give_to(&mut req);
        assert_eq!(req.mcp_config.as_ref(), Some(&file.0));
        // The command line is made of nothing else.
        let all = format!("{req:?}");
        assert!(!all.contains(TOKEN) && !all.contains("pane-tutor"), "{all}");
        files.close();
        fs::remove_dir_all(&d).unwrap();
    }

    #[core::prelude::v1::test]
    fn only_files_of_apps_that_are_gone_are_removed() {
        let d = scratch("pane-leftovers");
        let (other, own) = (RunFiles::new(&d), RunFiles::new(&d));
        let running = other.write(&[server("tutor", 1, TOKEN)]).unwrap();
        let crashed = own.root.join("crashed");
        fs::create_dir_all(&crashed).unwrap();
        fs::write(crashed.join(LOCK), "").unwrap();
        fs::write(crashed.join("a.json"), TOKEN).unwrap();
        own.remove_leftovers();
        assert!(!crashed.exists());
        assert!(running.0.exists());
        other.close();
        fs::remove_dir_all(&d).unwrap();
    }

    #[core::prelude::v1::test]
    fn permission_is_found_by_the_exact_program() {
        for rule in ["mcp__pane-tutor", "mcp__pane-tutor__run"] {
            assert!(is_rule_for(rule, "tutor"), "{rule}");
        }
        for rule in [
            "mcp__pane-tutor2",
            "mcp__pane-tutor-b__run",
            "mcp__tutor",
            "Bash(ls:*)",
        ] {
            assert!(!is_rule_for(rule, "tutor"), "{rule}");
        }
    }
}
