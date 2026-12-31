//! Talks to the real Codex CLI. Needs `codex` installed and a ChatGPT login in the folder
//! named by `CODEX_LIVE_HOME` (sign in once with `CODEX_HOME=<folder> codex login`). Run with
//! `CODEX_LIVE_HOME=<folder> cargo test -p agents --test codex_live -- --ignored --nocapture`.
//! It prints the parsed events. To record fixtures, run
//! `CODEX_HOME=<folder> codex exec --json --skip-git-repo-check -` directly and scrub the output.
use agents::codex::{self, CodexBackend};
use agents::{AgentBackend, AgentEvent, RunRequest};
use std::path::PathBuf;

fn home() -> PathBuf {
    std::env::var_os("CODEX_LIVE_HOME")
        .map(PathBuf::from)
        .expect("set CODEX_LIVE_HOME to a signed-in CODEX_HOME folder")
}

#[tokio::test]
#[ignore = "needs a signed-in codex CLI and makes a real request"]
async fn replies_and_resumes() {
    let home = home();
    assert!(codex::is_logged_in(&home).await.unwrap(), "not signed in");
    let work = std::env::temp_dir().join("sennit-codex-live");
    std::fs::create_dir_all(&work).unwrap();
    let req = |prompt: &str, resume: Option<String>| RunRequest {
        config_dir: home.clone(),
        prompt: prompt.into(),
        resume,
        cwd: Some(work.clone()),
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

    let mut run = CodexBackend
        .start(req("Remember the word MANGO. Reply only: ok", None))
        .unwrap();
    let (mut session, mut said) = (None, String::new());
    while let Some(ev) = run.recv().await {
        println!("{ev:?}");
        match ev {
            AgentEvent::Started { session_id } => session = Some(session_id),
            AgentEvent::TextDelta(t) => said.push_str(&t),
            AgentEvent::Done { is_error, .. } => assert!(!is_error),
            AgentEvent::Error(e) => panic!("{e}"),
            _ => {}
        }
    }
    assert!(!said.is_empty());
    let session = session.expect("session id");

    let mut run = CodexBackend
        .start(req("Which word did I ask you to remember?", Some(session)))
        .unwrap();
    let mut said = String::new();
    while let Some(ev) = run.recv().await {
        println!("{ev:?}");
        match ev {
            AgentEvent::TextDelta(t) => said.push_str(&t),
            AgentEvent::Error(e) => panic!("{e}"),
            _ => {}
        }
    }
    assert!(said.to_uppercase().contains("MANGO"), "got: {said}");
}

#[tokio::test]
#[ignore = "needs a signed-in codex CLI (sends no prompt)"]
async fn reads_usage() {
    let report = codex::fetch_usage(&home()).await.unwrap();
    println!("{report:#?}");
    assert!(!report.is_empty());
}
