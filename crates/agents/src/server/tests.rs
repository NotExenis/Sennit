use super::*;
use crate::claude::parse_line;
use crate::mode::Mode;
use std::time::Duration;

/// Says what it was asked to do; `sleep` never ends.
struct Echo;

impl ServerHost for Echo {
    fn call(self: Arc<Self>, call: ServerCall) -> Answering {
        Box::pin(async move {
            if matches!(&call, ServerCall::Run { command, .. } if command == "sleep") {
                std::future::pending::<()>().await;
            }
            let change = matches!(call, ServerCall::Edit { .. }).then(|| FileChange {
                path: "/srv/app/a".into(),
                original: Some("x".into()),
                created: false,
                diff: vec!["-x".into(), "+y".into()],
                hunks: Vec::new(),
            });
            ServerAnswer {
                change,
                ..ServerAnswer::text(format!("{call:?}"))
            }
        })
    }
}

fn tools() -> ServerTools {
    ServerTools {
        label: "deploy@web".into(),
        folder: "/srv/app".into(),
        system: "Linux".into(),
        user: "deploy".into(),
        machine: "web-1".into(),
        notes: vec![("/srv/app/CLAUDE.md".into(), "Use tabs.\n".into())],
        host: Arc::new(Echo),
    }
}

type Parser = Box<dyn FnMut(&str) -> Vec<AgentEvent> + Send>;

fn parser(rules: &[&str]) -> (Parser, Arc<Access>, mpsc::UnboundedReceiver<Input>) {
    let mut req = RunRequest::for_tests();
    req.allowed_tools = rules.iter().map(|r| r.to_string()).collect();
    let access = Arc::new(Access::new("/srv/app/", &req));
    let (tx, rx) = mpsc::unbounded_channel();
    let handler = Handler::new(tools(), access.clone(), tx);
    (Box::new(handler.around(parse_line)), access, rx)
}

fn ask(tool: &str, input: Value) -> String {
    json!({ "type": "control_request", "request_id": "q1", "request": {
        "subtype": "can_use_tool", "tool_name": tool, "input": input, "tool_use_id": "t1" } })
    .to_string()
}

fn call(tool: &str, input: Value) -> String {
    message(
        json!({ "id": 7, "method": "tools/call", "params": { "name": tool, "arguments": input,
        "_meta": { "claudecode/toolUseId": "t1" } } }),
    )
}

fn message(m: Value) -> String {
    json!({ "type": "control_request", "request_id": "m1", "request": {
        "subtype": "mcp_message", "server_name": SERVER, "message": m } })
    .to_string()
}

async fn result(rx: &mut mpsc::UnboundedReceiver<Input>) -> Value {
    let got = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;
    let Some(Input::Answer(line)) = got.expect("an answer") else {
        panic!("no answer");
    };
    let v: Value = serde_json::from_str(&line).unwrap();
    v["response"]["response"]["mcp_response"]["result"].clone()
}

fn behavior(events: &[AgentEvent]) -> String {
    let [AgentEvent::Reply(line)] = events else {
        panic!("{events:?}");
    };
    let v: Value = serde_json::from_str(line).unwrap();
    let r = &v["response"]["response"]["behavior"];
    r.as_str().unwrap_or_default().to_owned()
}

#[tokio::test]
async fn a_call_runs_only_after_a_yes_and_only_once() {
    let (mut parse, access, mut rx) = parser(&[]);
    let make = || json!({ "command": "make" });
    // The CLI may have rules of its own that let it through: ours count.
    assert!(parse(&call("Bash", make())).is_empty());
    assert_eq!(result(&mut rx).await["isError"], true);

    let asked = parse(&ask("mcp__sennit-remote__Bash", make()));
    let [AgentEvent::Asks(q)] = &asked[..] else {
        panic!("{asked:?}");
    };
    // As if it were Claude's own tool.
    assert!(q.call.is_shell() && q.call.detail == "make");
    access.agreed(q);
    parse(&call("Bash", json!({ "command": "make install" })));
    assert_eq!(result(&mut rx).await["isError"], true, "another command");
    parse(&call("Bash", make()));
    let done = result(&mut rx).await;
    assert_eq!(done["isError"], false);
    assert!(done["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("make"));
    parse(&call("Bash", make()));
    assert_eq!(result(&mut rx).await["isError"], true, "a second time");
}

#[tokio::test]
async fn what_need_not_be_asked_is_answered_here() {
    let (mut parse, _access, mut rx) = parser(&["Bash(make:*)"]);
    let make = json!({ "command": "make" });
    let yes = parse(&ask("mcp__sennit-remote__Bash", make.clone()));
    assert_eq!(behavior(&yes), "allow");
    parse(&call("Bash", make));
    assert_eq!(result(&mut rx).await["isError"], false);
    // The tools of this computer, should the CLI have them after all.
    let rm = json!({ "command": "ls" });
    assert_eq!(behavior(&parse(&ask("Bash", rm))), "deny");
    let web = parse(&ask("WebFetch", json!({ "url": "https://x.y" })));
    assert!(matches!(&web[..], [AgentEvent::Asks(_)]));
}

#[tokio::test]
async fn a_change_is_shown_with_the_result_of_its_call() {
    let (mut parse, _access, mut rx) = parser(&["Edit"]);
    let input = json!({ "file_path": "a", "old_string": "x", "new_string": "y" });
    let used = json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use",
        "id": "t1", "name": "mcp__sennit-remote__Edit", "input": input }] } });
    let events = parse(&used.to_string());
    assert!(
        matches!(&events[..], [AgentEvent::ToolUse { name, summary, .. }]
        if name == "Edit" && summary == "Edit a")
    );
    parse(&call("Edit", input));
    assert_eq!(result(&mut rx).await["isError"], false);
    let done = json!({ "type": "user", "message": { "content": [{ "type": "tool_result",
        "tool_use_id": "t1", "content": [{ "type": "text", "text": "ok" }] }] } });
    let events = parse(&done.to_string());
    let [AgentEvent::ToolResult {
        change: Some(c), ..
    }] = &events[..]
    else {
        panic!("{events:?}");
    };
    assert_eq!(c.path, std::path::Path::new("/srv/app/a"));
}

#[tokio::test]
async fn a_call_can_be_called_off_and_ends_with_the_run() {
    let (mut parse, _access, mut rx) = parser(&["Bash"]);
    parse(&call("Bash", json!({ "command": "sleep" })));
    let off = json!({ "method": "notifications/cancelled", "params": { "requestId": 7 } });
    assert_eq!(parse(&message(off)).len(), 1);
    parse(&call("Bash", json!({ "command": "echo" })));
    // The first one never answers.
    assert!(result(&mut rx).await["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("echo"));
    parse(&call("Bash", json!({ "command": "sleep" })));
    drop(parse);
    let end = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;
    assert!(end.expect("nothing is left running").is_none());
}

#[test]
fn a_request_cannot_bring_the_local_tools_back() {
    let mut req = RunRequest::for_tests();
    req.extra_args = ["--tools=Bash", "--permission-mode=acceptEdits", "--agent=x"]
        .map(String::from)
        .into();
    req.allowed_tools = [
        "Bash",
        "Read(//x/**)",
        "WebFetch",
        "mcp__sennit-remote",
        "mcp__gh",
    ]
    .map(String::from)
    .into();
    let args = args(&mut req);
    assert_eq!(req.extra_args, ["--agent=x"]);
    assert_eq!(req.allowed_tools, ["WebFetch", "mcp__gh"]);
    let tools = args[0].strip_prefix("--tools=").unwrap();
    assert!(tools.split(',').all(|t| !LOCAL_TOOLS.contains(&t.trim())));
}

#[test]
fn the_tools_fit_the_mode_and_what_is_told_names_the_place() {
    let names = |reads| -> Vec<String> {
        let list = calls::list(reads);
        list.iter()
            .map(|t| t["name"].as_str().unwrap().into())
            .collect()
    };
    assert_eq!(names(false).len(), 8);
    assert!(!names(Mode::Ask.only_reads()).contains(&"Edit".to_owned()));
    let told = guidance(&tools());
    for part in [
        "deploy@web",
        "web-1",
        "`/srv/app`",
        "Use tabs.",
        "/srv/app/CLAUDE.md",
    ] {
        assert!(told.contains(part), "{part}");
    }
}

#[test]
fn a_mentioned_file_is_not_read_on_this_computer() {
    let text = "@/etc/hosts and\n@~/.ssh/id (or \u{a0}@\"/a b\"), a@b.c";
    let sent = without_mentions(text);
    let free = |t: &str| {
        let all: Vec<char> = t.chars().collect();
        (0..all.len()).any(|i| all[i] == '@' && (i == 0 || all[i - 1].is_whitespace()))
    };
    assert!(free(text) && !free(&sent), "{sent:?}");
    assert!(sent.contains("a@b.c"));
    assert_eq!(sent.replace("\u{2060}@", "@"), text);
}
