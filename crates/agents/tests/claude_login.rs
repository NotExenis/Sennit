//! Every way the app starts Claude must run as the chosen account, not on an API key that
//! happens to be in the environment. Uses a stand-in `claude` that writes down what it got.
//! One test only: it changes the environment of its whole process.
#![cfg(unix)]

use agents::{AgentBackend, RunRequest};
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn no_way_of_starting_claude_passes_an_api_key_on() {
    let d = std::env::temp_dir().join(format!("sennit-test-login-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let (bin, account) = (d.join("bin"), d.join("account"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&account).unwrap();
    let exe = bin.join("claude");
    let log = d.join("log");
    let script = format!(
        "#!/bin/sh\necho \"$ANTHROPIC_API_KEY|$ANTHROPIC_AUTH_TOKEN|$CLAUDE_CODE_OAUTH_TOKEN|$CLAUDE_CONFIG_DIR\" >> '{}'\n",
        log.display()
    );
    std::fs::write(&exe, script).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{path}", bin.display()));
    for var in [
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
    ] {
        std::env::set_var(var, "leaked");
    }

    // What they return does not matter: the stand-in answers nothing.
    let _ = agents::claude::login(&account).await;
    let _ = agents::claude::is_logged_in(&account).await;
    let _ = agents::claude::fetch_usage(&account).await;
    let _ = agents::claude::complete(&account, "hi".into(), None).await;
    let turn = RunRequest {
        config_dir: account.clone(),
        prompt: "hi".into(),
        resume: None,
        cwd: Some(d.clone()),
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
    let mut run = agents::claude::ClaudeBackend.start(turn).unwrap();
    while run.recv().await.is_some() {}

    let log = std::fs::read_to_string(&log).unwrap();
    let want = format!("|||{}", account.display());
    assert_eq!(log.lines().count(), 5, "{log}");
    assert!(log.lines().all(|l| l == want), "{log}");
    let _ = std::fs::remove_dir_all(&d);
}
