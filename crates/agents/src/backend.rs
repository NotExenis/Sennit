use crate::event::{AgentEvent, RunRequest};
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
pub struct RunInput(pub(crate) mpsc::UnboundedSender<String>);

impl RunInput {
    /// Queues `text` for the running CLI. Never blocks; false once the run no longer takes input.
    pub fn send(&self, text: &str) -> bool {
        self.0.send(text.to_owned()).is_ok()
    }
}

/// A provider adapter. A run always ends with `Done` or `Error` unless cancelled.
/// Must be called inside a tokio runtime.
pub trait AgentBackend {
    fn start(&self, req: RunRequest) -> std::io::Result<Run>;
}
