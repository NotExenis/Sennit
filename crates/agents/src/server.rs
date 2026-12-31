//! Claude working on a server: the CLI runs here, with the user's login, but its own shell and file
//! tools are off. In their place it gets ours, which the app carries out over its SSH connection.
//! The CLI reaches them over its stdin and stdout, like the tools for the pane, so there is no port
//! and no process.
//!
//! Outside this module they have the names of Claude's own (`Bash`, `Edit`): what is shown, asked and
//! remembered works the same. `access` decides what may run, not the CLI, whose rules for commands
//! do not work for tools it does not know.
mod access;
mod calls;

pub use access::reads_only;
pub(crate) use access::Access;
pub use calls::{Search, ServerCall};

use crate::backend::Input;
use crate::event::{AgentEvent, FileChange, RunRequest};
use crate::open_pane::reply;
use crate::permissions::{answer_line, parse_question, Answer};
use access::Verdict;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinSet};

/// The name of the server as the CLI knows it.
pub const SERVER: &str = "sennit-remote";
/// What the names of the tools begin with there.
const PREFIX: &str = "mcp__sennit-remote__";
/// What a path to a file of a program for the pane begins with. Those are on this computer.
pub const PANE_PATH: &str = "pane:";

/// The CLI's own tools that may stay: none of them touches this computer.
const OWN_TOOLS: &str = "Agent,AskUserQuestion,SendMessage,Skill,TaskCreate,TaskGet,TaskList,\
    TaskStop,TaskUpdate,TodoWrite,ToolSearch,WebFetch,WebSearch";
/// Those that would work on this computer. Not there, and refused should they ever be.
const LOCAL_TOOLS: [&str; 13] = [
    "Bash",
    "BashOutput",
    "Edit",
    "EnterWorktree",
    "Glob",
    "Grep",
    "KillShell",
    "LSP",
    "Monitor",
    "NotebookEdit",
    "PowerShell",
    "Read",
    "Write",
];

/// The start of the answer to a call that failed because the server cannot be reached.
pub const LOST: &str = "The connection to the server was lost.";

pub type Answering = Pin<Box<dyn Future<Output = ServerAnswer> + Send>>;

/// Carries out the calls. One for each run; dropping it ends what it still has running.
pub trait ServerHost: Send + Sync {
    fn call(self: Arc<Self>, call: ServerCall) -> Answering;
}

/// What came of a call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerAnswer {
    pub text: String,
    /// A picture that was read: its type and its content as base64.
    pub image: Option<(String, String)>,
    pub is_error: bool,
    /// The change to a file, with the path on the server.
    pub change: Option<FileChange>,
}

impl ServerAnswer {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::text(text)
        }
    }
}

/// The server a run works on.
#[derive(Clone)]
pub struct ServerTools {
    /// `user@host`, as the user knows it.
    pub label: String,
    /// The project's folder there.
    pub folder: String,
    /// `Linux x86_64, Ubuntu 22.04`, the user and the name of the machine.
    pub system: String,
    pub user: String,
    pub machine: String,
    /// The project's `CLAUDE.md` files: path and text.
    pub notes: Vec<(String, String)>,
    pub host: Arc<dyn ServerHost>,
}

impl std::fmt::Debug for ServerTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ServerTools({}:{})", self.label, self.folder)
    }
}

/// Told to the agent, which otherwise goes by what the CLI says about this computer.
pub(crate) fn guidance(s: &ServerTools) -> String {
    let mut text = format!(
        "# You work on a server\n\n\
         The project is on a server, and so is everything the user asks you to do. You reach it \
         through the tools `{PREFIX}*`: they run there, over the user's SSH connection.\n\
         - Server: {} (machine `{}`, user `{}`, {})\n\
         - Project folder, where every command starts: `{}`\n\n\
         What is said elsewhere about the working directory, platform, shell, OS version and git \
         is about the user's own computer, where only this program runs. Ignore it. You have no \
         tools for files or commands on that computer, and other MCP servers or a skill's files may \
         be there: say so if that matters. When someone writes of Bash, Read, Edit, Write, Grep or \
         Glob, the tool of that name on the server is meant. If the connection is lost, stop and \
         tell the user to reconnect. This may be a machine others depend on: look before you \
         change something outside the project, and say what you are going to do.",
        s.label, s.machine, s.user, s.system, s.folder
    );
    for (path, notes) in &s.notes {
        text.push_str(&format!(
            "\n\n# Instructions of the project, from `{path}` on the server\n\n\
             (Files it names with an @ are not included. Read them when they matter.)\n\n{}",
            notes.trim()
        ));
    }
    text
}

/// For `--mcp-config`.
pub(crate) fn config() -> String {
    json!({ "mcpServers": { SERVER: { "type": "sdk", "name": SERVER } } }).to_string()
}

/// Whether the rule is about a tool the CLI still has itself.
fn is_for_cli(rule: &str) -> bool {
    !is_for_server(rule)
}

/// Whether a rule is about a tool that works on the server in such a run, and on this computer in any
/// other: what was allowed for one does not count for the other.
pub fn is_for_server(rule: &str) -> bool {
    let tool = rule.split('(').next().unwrap_or_default().trim();
    LOCAL_TOOLS.contains(&tool) || tool.starts_with("mcp__sennit-remote")
}

/// Changes a request into one for a server: no option or rule may bring the local tools back.
pub(crate) fn args(req: &mut RunRequest) -> Vec<String> {
    const LOOSEN: [&str; 4] = [
        "--tools=",
        "--allowedTools=",
        "--permission-mode=",
        "--add-dir=",
    ];
    req.extra_args
        .retain(|a| !LOOSEN.iter().any(|l| a.starts_with(l)));
    req.allowed_tools.retain(|r| is_for_cli(r));
    vec![
        format!("--tools={OWN_TOOLS}"),
        format!("--mcp-config={}", config()),
    ]
}

/// For `--disallowedTools`: goes before anything the user's own settings of the CLI allow.
pub(crate) fn denied() -> impl Iterator<Item = String> {
    LOCAL_TOOLS.iter().map(|t| t.to_string())
}

/// A message for the CLI of such a run. For an `@/etc/hosts` it would read that file on this computer
/// by itself and send it along, also with its file tools off. A word joiner before the sign, which
/// nobody sees, keeps it from that; the agent reads the file on the server then.
pub(crate) fn without_mentions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before = ' ';
    for c in text.chars() {
        // What JavaScript takes for a space, too.
        if c == '@' && (before.is_whitespace() || before == '\u{feff}') {
            out.push(JOINER);
        }
        out.push(c);
        before = c;
    }
    out
}

const JOINER: char = '\u{2060}';

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Stands between the CLI's output and the parser: answers the calls and what need not be asked.
pub(crate) struct Handler {
    tools: ServerTools,
    access: Arc<Access>,
    /// To the CLI's stdin.
    answers: mpsc::UnboundedSender<Input>,
    calls: JoinSet<()>,
    /// Calls at work, by their number in the protocol.
    running: HashMap<String, AbortHandle>,
    /// What calls changed, by the id the CLI gave them.
    changes: Arc<Mutex<HashMap<String, FileChange>>>,
}

impl Handler {
    pub(crate) fn new(
        tools: ServerTools,
        access: Arc<Access>,
        answers: mpsc::UnboundedSender<Input>,
    ) -> Self {
        Self {
            tools,
            access,
            answers,
            calls: JoinSet::new(),
            running: HashMap::new(),
            changes: Default::default(),
        }
    }

    /// The parser for a whole run around the one for what is not about the server.
    pub(crate) fn around(
        mut self,
        mut inner: impl FnMut(&str) -> Vec<AgentEvent> + Send,
    ) -> impl FnMut(&str) -> Vec<AgentEvent> + Send {
        move |line| {
            if line.contains("\"control_request\"") {
                if let Some(events) = self.request(line) {
                    return events;
                }
            }
            // As whole values only: inside a text the quotes are escaped.
            let line = line.replace(&format!("\"{PREFIX}"), "\"");
            // It repeats the messages it was sent.
            let mut events = inner(&line.replace(&format!("{JOINER}@"), "@"));
            events.iter_mut().for_each(|e| self.add_change(e));
            events
        }
    }

    /// The CLI does not know what our tools changed.
    fn add_change(&self, event: &mut AgentEvent) {
        match event {
            AgentEvent::ToolResult { id, change, .. } => {
                if let Some(made) = lock(&self.changes).remove(id) {
                    *change = Some(made);
                }
            }
            AgentEvent::Subagent { event, .. } => self.add_change(event),
            _ => {}
        }
    }

    fn request(&mut self, line: &str) -> Option<Vec<AgentEvent>> {
        let mut v: Value = serde_json::from_str(line).ok()?;
        let r = &v["request"];
        match r["subtype"].as_str()? {
            "mcp_message" if r["server_name"] == SERVER => self.message(&v),
            "can_use_tool" => {
                let tool = r["tool_name"].as_str()?;
                let own = tool.strip_prefix(PREFIX).map(str::to_owned);
                if own.is_none() && !LOCAL_TOOLS.contains(&tool) {
                    return None;
                }
                if let Some(own) = &own {
                    v["request"]["tool_name"] = own.as_str().into();
                }
                let mut q = parse_question(&v)?;
                let verdict = match own {
                    Some(_) => self.access.judge(&q.call.tool, &q.input),
                    None => Verdict::Never,
                };
                Some(vec![match verdict {
                    Verdict::Free => {
                        self.access.agreed(&q);
                        let yes = Answer::Allow { rules: Vec::new() };
                        AgentEvent::Reply(answer_line(&q, &yes))
                    }
                    Verdict::Ask { protected } => {
                        q.protected = protected;
                        AgentEvent::Asks(q)
                    }
                    Verdict::Never => AgentEvent::Reply(answer_line(&q, &Answer::Deny)),
                }])
            }
            _ => None,
        }
    }

    fn message(&mut self, v: &Value) -> Option<Vec<AgentEvent>> {
        let id = v["request_id"].as_str()?.to_owned();
        let message = &v["request"]["message"];
        let rpc = message["id"].clone();
        let params = &message["params"];
        let answer = |body: Value| {
            let mut m = json!({ "jsonrpc": "2.0", "id": rpc });
            m.as_object_mut()?.extend(body.as_object()?.clone());
            Some(vec![AgentEvent::Reply(reply(&id, m))])
        };
        match message["method"].as_str().unwrap_or_default() {
            "tools/call" => {
                self.start(id, rpc, params);
                Some(Vec::new())
            }
            "tools/list" => {
                let tools = calls::list(self.access.only_reads());
                answer(json!({ "result": { "tools": tools } }))
            }
            "initialize" => answer(json!({ "result": {
                "protocolVersion": params["protocolVersion"],
                "capabilities": { "tools": {} },
                "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
            } })),
            "notifications/cancelled" => {
                if let Some(call) = self.running.remove(&params["requestId"].to_string()) {
                    call.abort();
                }
                answer(json!({ "result": {} }))
            }
            // Notifications want no answer, but the CLI waits for one to its own request.
            method if rpc.is_null() || method == "ping" => answer(json!({ "result": {} })),
            _ => {
                let error = json!({ "code": -32601, "message": "There is no such method." });
                answer(json!({ "error": error }))
            }
        }
    }

    /// Carries out a call beside everything else.
    fn start(&mut self, id: String, rpc: Value, params: &Value) {
        while self.calls.try_join_next().is_some() {}
        self.running.retain(|_, c| !c.is_finished());
        let tool = params["name"].as_str().unwrap_or_default();
        let input = &params["arguments"];
        // Whatever the CLI thinks: only what was allowed here runs.
        let call = if self.access.may_run(tool, input) {
            ServerCall::parse(tool, input)
        } else {
            Err("This was not allowed, so it was not run.".into())
        };
        let (host, answers) = (self.tools.host.clone(), self.answers.clone());
        let changes = self.changes.clone();
        let use_id = params["_meta"]["claudecode/toolUseId"]
            .as_str()
            .map(str::to_owned);
        let number = rpc.to_string();
        let work = async move {
            let done = match call {
                Ok(call) => host.call(call).await,
                Err(why) => ServerAnswer::error(why),
            };
            if let (Some(id), Some(change)) = (use_id, done.change) {
                lock(&changes).insert(id, change);
            }
            let mut content = vec![json!({ "type": "text", "text": done.text })];
            if let Some((kind, data)) = done.image {
                content = vec![json!({ "type": "image", "mimeType": kind, "data": data })];
            }
            let result = json!({ "content": content, "isError": done.is_error });
            let message = json!({ "jsonrpc": "2.0", "id": rpc, "result": result });
            let _ = answers.send(Input::Answer(reply(&id, message)));
        };
        let handle = self.calls.spawn(work);
        self.running.insert(number, handle);
    }
}

#[cfg(test)]
mod tests;
