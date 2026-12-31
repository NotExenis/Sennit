//! The assistant's quick way of working, without the app: `cargo run -p agents --example pilot --
//! <Claude config dir> <model> <server program> <state dir> "<request>"...`. It works the desktop
//! it runs on.
use agents::mcp::{McpServer, Transport};
use agents::pilot::{Pilot, Request};
use agents::{AgentEvent, RunRequest};
use std::time::Instant;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, model, command, state, requests @ ..] = args.as_slice() else {
        eprintln!("give: <config dir> <model> <server program> <state dir> \"<request>\"...");
        return;
    };
    let pilot = Pilot::default();
    for (i, message) in requests.iter().enumerate() {
        println!("> {message}");
        let request = Request {
            full: RunRequest {
                config_dir: dir.into(),
                prompt: message.clone(),
                resume: None,
                cwd: Some(std::env::temp_dir()),
                allow_edits: false,
                mode: Default::default(),
                model: Some(model.clone()),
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
            },
            message: message.clone(),
            prior: i * 2,
            about: String::new(),
            model: Some(model.clone()),
            memory: std::env::var_os("MEMORY").map(Into::into),
            server: McpServer {
                name: "computer".into(),
                transport: Transport::Stdio {
                    command: command.clone(),
                    args: vec![state.clone()],
                    env: Vec::new(),
                },
                enabled: true,
                trusted: true,
            },
        };
        let start = Instant::now();
        let mut run = pilot.start(request);
        while let Some(event) = run.recv().await {
            let at = start.elapsed().as_secs_f32();
            match event {
                AgentEvent::ToolUse { summary, .. } => println!("{at:5.2} {summary}"),
                AgentEvent::ToolResult { is_error: true, .. } => println!("{at:5.2} failed"),
                AgentEvent::ToolResult { .. } => {}
                AgentEvent::Done { text, .. } => println!("{at:5.2} done: {text}"),
                AgentEvent::Error(e) => println!("{at:5.2} error: {e}"),
                AgentEvent::ContextSize(n) => println!("{at:5.2} ({n} tokens)"),
                _ => {}
            }
        }
        println!("asks: {}", pilot.asks());
    }
}
