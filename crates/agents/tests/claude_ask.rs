//! Permission questions during a turn, with a stand-in `claude`: the question reaches the app,
//! the answer reaches the CLI, and a chat for which it cannot ask keeps removals blocked.
//! One test only: it changes the environment of its whole process.
#![cfg(unix)]

use agents::claude::{probe, ClaudeBackend};
use agents::{AgentBackend, AgentEvent, Answer, RunRequest};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// Asks to run `rm a.txt` if it may ask, and replies with the answer it got.
const CLAUDE: &str = r#"#!/bin/sh
case "$*" in
  --help) echo "  --permission-prompts <target>"; exit;;
esac
printf '%s\n' "$@" > "$CLAUDE_CONFIG_DIR/args"
read -r prompt
got=blocked
case "$*" in *--permission-prompt-tool=stdio*)
  echo '{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm a.txt"},"tool_use_id":"t1"}}'
  read -r answer
  case "$answer" in *'"behavior":"allow"'*) got=yes;; *) got=no;; esac;;
esac
echo "{\"type\":\"result\",\"result\":\"$got\",\"is_error\":false,\"session_id\":\"s\"}"
"#;

fn request(dir: &Path, ask: bool, extra_args: Vec<String>) -> RunRequest {
    RunRequest {
        config_dir: dir.to_path_buf(),
        prompt: "go".into(),
        resume: None,
        cwd: Some(dir.to_path_buf()),
        allow_edits: true,
        model: None,
        effort: None,
        allowed_tools: vec!["Bash".into()],
        ask,
        approved_removals: Vec::new(),
        allow_shell: false,
        instructions: String::new(),
        mcp_config: None,
        mcp_own: Vec::new(),
        extra_args,
        images: Vec::new(),
    }
}

/// How many questions came, the reply, and the arguments the CLI got.
async fn turn(req: RunRequest, answer: Answer) -> (usize, String, Vec<String>) {
    let dir = req.config_dir.clone();
    let mut run = ClaudeBackend.start(req).unwrap();
    let input = run.input().unwrap();
    let (mut asked, mut reply) = (0, String::new());
    while let Some(ev) = run.recv().await {
        match ev {
            AgentEvent::Asks(q) => {
                assert!(q.call.is_removal());
                asked += 1;
                assert!(input.answer(&q, &answer));
            }
            AgentEvent::Done { text, .. } => reply = text,
            AgentEvent::Error(e) => panic!("{e}"),
            _ => {}
        }
    }
    let args = std::fs::read_to_string(dir.join("args")).unwrap();
    (asked, reply, args.lines().map(str::to_owned).collect())
}

#[tokio::test]
async fn questions_are_answered_during_the_turn_and_removals_never_slip_through() {
    let d = std::env::temp_dir().join(format!("sennit-test-ask-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("claude"), CLAUDE).unwrap();
    std::fs::set_permissions(d.join("claude"), PermissionsExt::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{path}", d.display()));
    let yes = || Answer::Allow { rules: Vec::new() };
    let has = |args: &[String], a: &str| args.iter().any(|x| x == a);

    // Before the CLI is known to be able to ask, removals are blocked as ever.
    let (asked, reply, args) = turn(request(&d, true, Vec::new()), yes()).await;
    assert_eq!((asked, reply.as_str()), (0, "blocked"));
    assert!(has(&args, "--disallowedTools") && has(&args, "Bash(rm:*)"));

    probe().await;
    let (asked, reply, args) = turn(request(&d, true, Vec::new()), yes()).await;
    assert_eq!((asked, reply.as_str()), (1, "yes"));
    // Asked about instead of blocked: every rule is in the settings.
    let settings = args.iter().find_map(|a| a.strip_prefix("--settings="));
    let settings: serde_json::Value = serde_json::from_str(settings.unwrap()).unwrap();
    let ask = settings["permissions"]["ask"].as_array().unwrap();
    assert_eq!(ask.len(), agents::removal_rules().len());
    assert!(!has(&args, "Bash(rm:*)"));

    let (asked, reply, _) = turn(request(&d, true, Vec::new()), Answer::Deny).await;
    assert_eq!((asked, reply.as_str()), (1, "no"));

    // The CLI uses only one `--settings`, so ours would be lost: blocked, not asked.
    let own = vec!["--settings={}".to_string()];
    for (ask, extra) in [(true, own), (false, Vec::new())] {
        let (asked, reply, args) = turn(request(&d, ask, extra), yes()).await;
        assert_eq!((asked, reply.as_str()), (0, "blocked"));
        assert!(has(&args, "Bash(rm:*)"));
    }
    let _ = std::fs::remove_dir_all(&d);
}
