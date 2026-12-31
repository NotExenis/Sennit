//! Smoke test of `ClaudeBackend`: one turn, then a resumed turn on the same account.
//!   cargo run -p agents --example spike_claude -- <config_dir>
use agents::claude::ClaudeBackend;
use agents::{AgentBackend, AgentEvent, RunRequest};

async fn turn(dir: &str, prompt: &str, resume: Option<String>) -> Option<String> {
    let mut run = ClaudeBackend
        .start(RunRequest {
            config_dir: dir.into(),
            prompt: prompt.into(),
            resume,
            cwd: None,
            allow_edits: false,
            mode: Default::default(),
            model: None,
            effort: None,
            allowed_tools: Vec::new(),
            ask: false,
            todos: false,
            approved_removals: Vec::new(),
            allow_shell: false,
            instructions: String::new(),
            mcp_config: None,
            mcp_own: Vec::new(),
            panes: None,
            server: None,
            extra_args: Vec::new(),
            images: Vec::new(),
        })
        .expect("start");
    let mut session = None;
    while let Some(ev) = run.recv().await {
        match ev {
            AgentEvent::Started { session_id } => session = Some(session_id),
            AgentEvent::TextDelta(t) => print!("{t}"),
            AgentEvent::Done { is_error, .. } => println!("\n[done error={is_error}]"),
            AgentEvent::Error(e) => println!("\n[error] {e}"),
            AgentEvent::Usage(_)
            | AgentEvent::Asks(_)
            | AgentEvent::AskEnded(_)
            | AgentEvent::OpensPane(_)
            | AgentEvent::ServersGiven { .. }
            | AgentEvent::Reply(_)
            | AgentEvent::Denied(_)
            | AgentEvent::InputUsed(_)
            | AgentEvent::SubagentStarted { .. }
            | AgentEvent::Subagent { .. }
            | AgentEvent::SubagentDone { .. }
            | AgentEvent::TurnDone { .. }
            | AgentEvent::Thinking(_)
            | AgentEvent::Todo(_)
            | AgentEvent::ToolUse { .. }
            | AgentEvent::ToolResult { .. }
            | AgentEvent::Model(_)
            | AgentEvent::ContextSize(_)
            | AgentEvent::ContextWindows(_)
            | AgentEvent::Spent(_)
            | AgentEvent::BackgroundCommands(_) => {}
        }
    }
    session
}

#[tokio::main]
async fn main() {
    let dir = std::env::args().nth(1).expect("config dir");
    let s = turn(&dir, "Remember the code word PELICAN. Reply only: ok", None).await;
    turn(&dir, "What was the code word? One word.", s).await;
}
