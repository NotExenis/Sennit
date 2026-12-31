use crate::event::{AgentEvent, RunRequest};
use crate::mcp::McpServer;
use crate::open_pane::{self, PaneCall};
use crate::permissions::{Answer, Question};
use crate::server::Access;
use std::sync::Arc;
use tokio::sync::mpsc;

/// A running turn. Dropping it cancels the run and ends the CLI process, with the commands it
/// runs in the background.
pub struct Run {
    rx: mpsc::Receiver<AgentEvent>,
    input: Option<RunInput>,
}

impl Run {
    /// `rx` is all that keeps the run going: its task ends once this is dropped.
    pub(crate) fn new(rx: mpsc::Receiver<AgentEvent>) -> Self {
        Self { rx, input: None }
    }

    pub(crate) fn with_input(mut self, input: RunInput) -> Self {
        self.input = Some(input);
        self
    }

    /// Next event, or `None` once the run has ended.
    pub async fn recv(&mut self) -> Option<AgentEvent> {
        self.rx.recv().await
    }

    /// A handle for sending more messages while the run works, if the CLI can take them.
    pub fn input(&self) -> Option<RunInput> {
        self.input.clone()
    }
}

/// Sends a message into a running turn. The run reports `AgentEvent::InputUsed` when the agent
/// has read it; a message the agent never read before `Done` was not used at all.
#[derive(Clone, Debug)]
pub struct RunInput {
    pub(crate) lines: mpsc::UnboundedSender<Input>,
    /// What the agent may do, when it works on a server.
    pub(crate) access: Option<Arc<Access>>,
}

/// What goes to a running CLI.
#[derive(Clone, Debug)]
pub(crate) enum Input {
    Message(String),
    /// The answer to a question, as the line to write.
    Answer(String),
}

impl RunInput {
    /// Queues `text` for the running CLI. Never blocks; false once the run no longer takes input.
    pub fn send(&self, text: &str) -> bool {
        self.lines.send(Input::Message(text.to_owned())).is_ok()
    }

    /// Answers a question the run asked (`AgentEvent::Asks`). False once the run is over.
    pub fn answer(&self, question: &Question, answer: &Answer) -> bool {
        let mut answer = answer.clone();
        if let (Some(access), Answer::Allow { rules }) = (&self.access, &mut answer) {
            // Before the call comes. For the CLI's own tools only the rules concern it.
            *rules = access.add_rules(rules);
            access.agreed(question);
        }
        let line = crate::permissions::answer_line(question, &answer);
        self.lines.send(Input::Answer(line)).is_ok()
    }

    /// Gives the agent more MCP servers while it waits with `call`. `AgentEvent::ServersGiven`
    /// tells when it has their tools.
    pub fn give_servers(&self, call: &PaneCall, servers: &[McpServer]) -> bool {
        let line = open_pane::give_line(call, servers);
        self.lines.send(Input::Answer(line)).is_ok()
    }

    /// Tells the agent what came of its call to open a program.
    pub fn answer_pane(&self, call: &PaneCall, result: Result<&str, &str>) -> bool {
        let line = open_pane::answer_line(call, result);
        self.lines.send(Input::Answer(line)).is_ok()
    }
}

/// A provider adapter. A run always ends with `Done` or `Error` unless cancelled.
/// Must be called inside a tokio runtime.
pub trait AgentBackend {
    fn start(&self, req: RunRequest) -> std::io::Result<Run>;
}
