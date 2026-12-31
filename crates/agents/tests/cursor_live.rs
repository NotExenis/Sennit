//! Talks to the real Cursor CLI (needs it installed and signed in). Run with
//! `cargo test -p agents --test cursor_live -- --ignored`.
use agents::cursor::CursorBackend;
use agents::{AgentBackend, AgentEvent, RunRequest};

#[tokio::test]
#[ignore = "needs a signed-in cursor-agent and makes a real request"]
async fn streams_a_reply_and_resumes() {
    let dir = std::env::temp_dir().join("sennit-cursor-live");
    std::fs::create_dir_all(&dir).unwrap();
    let req = |prompt: &str, resume: Option<String>| RunRequest {
        config_dir: dir.join("cfg"),
        prompt: prompt.into(),
        resume,
        cwd: Some(dir.clone()),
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
    };

    let mut run = CursorBackend
        .start(req("Remember the word MANGO. Reply only: ok", None))
        .unwrap();
    let (mut session, mut streamed) = (None, String::new());
    while let Some(ev) = run.recv().await {
        match ev {
            AgentEvent::Started { session_id } => session = Some(session_id),
            AgentEvent::TextDelta(t) => streamed.push_str(&t),
            AgentEvent::Done { is_error, .. } => assert!(!is_error),
            AgentEvent::Error(e) => panic!("{e}"),
            _ => {}
        }
    }
    assert!(!streamed.is_empty());
    let session = session.expect("session id");

    let mut run = CursorBackend
        .start(req("Which word did I ask you to remember?", Some(session)))
        .unwrap();
    let mut done = String::new();
    while let Some(ev) = run.recv().await {
        if let AgentEvent::Done { text, .. } = ev {
            done = text;
        }
    }
    assert!(done.to_uppercase().contains("MANGO"), "got: {done}");
}
