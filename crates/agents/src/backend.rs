use crate::event::{AgentEvent, RunRequest};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// A running turn. Dropping it cancels the run and kills the CLI process.
pub struct Run {
    rx: mpsc::Receiver<AgentEvent>,
    task: JoinHandle<()>,
    input: Option<RunInput>,
}

impl Run {
    pub(crate) fn new(rx: mpsc::Receiver<AgentEvent>, task: JoinHandle<()>) -> Self {
        Self {
            rx,
            task,
            input: None,
        }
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

impl Drop for Run {
    fn drop(&mut self) {
        self.task.abort();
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
