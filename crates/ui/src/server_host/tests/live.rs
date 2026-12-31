//! Against a real SSH server that may be thrown away, for example a container. Ignored: set
//! `SENNIT_TEST_SSH` (`user@host:port`), `SENNIT_TEST_KEY`, `SENNIT_TEST_KNOWN` (a known_hosts file)
//! and `SENNIT_TEST_DIR` (an empty folder there), then run
//! `cargo test -p ui server_host -- --ignored --test-threads=1`. For the test of a connection that
//! breaks: `SENNIT_TEST_CUT` and `SENNIT_TEST_JOIN`, commands to run here that cut the server off and
//! bring it back, and `SENNIT_TEST_FREEZE` and `SENNIT_TEST_THAW`, and `SENNIT_TEST_PS`, which
//! lists the processes there without SSH. `SENNIT_TEST_LOG`: a file that gets
//! a line for each case.
use super::super::*;
use std::process::Command;
use std::time::Instant;

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}, see the top of this file"))
}

fn session() -> Session {
    let target = remote::Target::parse(&var("SENNIT_TEST_SSH")).unwrap();
    let args = [
        "-F".into(),
        "none".into(),
        "-o".into(),
        format!("UserKnownHostsFile={}", var("SENNIT_TEST_KNOWN")),
        "-o".into(),
        format!("IdentityFile={}", var("SENNIT_TEST_KEY")),
        "-o".into(),
        "IdentitiesOnly=yes".into(),
    ];
    let dir = std::env::temp_dir().join(format!("sennit-hl-{}", std::process::id()));
    Session::new(target, remote::control_dir(&dir)).with_ssh_args(args.into())
}

async fn host() -> Arc<Host> {
    let session = session();
    let dir = var("SENNIT_TEST_DIR");
    let facts = session.facts(&dir).await.unwrap();
    Arc::new(Host {
        path: facts.path,
        ..super::host(session, &dir, Vec::new())
    })
}

/// Notes what came of a case, then fails if it is wrong.
fn case(name: &str, ok: bool, came: impl std::fmt::Display) {
    use std::io::Write;
    let came: String = came.to_string().chars().take(300).collect();
    if let Ok(log) = std::env::var("SENNIT_TEST_LOG") {
        let secs = |t: std::io::Result<std::time::SystemTime>| {
            let t = t.unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            t.duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs())
        };
        let built = std::env::current_exe().and_then(|e| e.metadata()?.modified());
        let line = serde_json::json!({
            "layer": "the tools over SSH", "case": name, "ok": ok, "note": came,
            "code": secs(built), "at": secs(Ok(std::time::SystemTime::now())),
        });
        let mut f = std::fs::File::options()
            .append(true)
            .create(true)
            .open(log)
            .unwrap();
        writeln!(f, "{line}").unwrap();
    }
    assert!(ok, "{name}: {came}");
}

fn run(command: &str) -> ServerCall {
    ServerCall::Run {
        command: command.into(),
        limit: Duration::from_secs(60),
        background: false,
    }
}

async fn text(h: &Arc<Host>, c: &str) -> String {
    h.clone().call(run(c)).await.text
}

/// Waits until no process there has `what` in its command line.
async fn gone(what: &str, limit: Duration) -> Option<Duration> {
    let (h, began) = (host().await, Instant::now());
    while began.elapsed() < limit {
        let left = text(&h, "ps -eo args 2>/dev/null || ps w").await;
        if !left.lines().any(|l| l.trim_end().ends_with(what)) {
            return Some(began.elapsed());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    None
}

fn sh(name: &str) {
    let done = Command::new("sh")
        .args(["-c", &var(name)])
        .status()
        .unwrap();
    assert!(done.success(), "{name}");
}

#[tokio::test]
#[ignore = "needs a test ssh server, see the top of the file"]
async fn commands_and_files() {
    let h = host().await;
    let dir = var("SENNIT_TEST_DIR");
    let said = text(&h, "whoami; pwd").await;
    let user = var("SENNIT_TEST_SSH");
    let user = user.split('@').next().unwrap();
    // As a terminal does it, which has nothing of ours in between.
    let mut ssh = session().terminal_command(None);
    ssh.splice(
        1..1,
        ["-T", "-F", "none", "-o", "BatchMode=yes"].map(String::from),
    );
    ssh.splice(
        1..1,
        [
            "-i".into(),
            var("SENNIT_TEST_KEY"),
            "-o".into(),
            format!("UserKnownHostsFile={}", var("SENNIT_TEST_KNOWN")),
        ],
    );
    ssh.push(format!("cd '{dir}'; hostname; whoami; pwd"));
    let there = Command::new(&ssh[0]).args(&ssh[1..]).output().unwrap();
    let there = String::from_utf8_lossy(&there.stdout).into_owned();
    let ours = text(&h, "hostname; whoami; pwd").await;
    case(
        "commands run where the SSH terminal is",
        said == format!("{user}\n{dir}\n") && there.ends_with(&ours),
        ours.replace('\n', " "),
    );
    case(
        "start-up text of the shell stays out",
        there != ours && !ours.to_lowercase().contains("noise"),
        format!("the terminal also says {:?}", there.lines().next()),
    );

    let odd = "new dir/ü \"q\" it's $HOME.txt";
    let write = |c: &str| ServerCall::Write {
        path: odd.into(),
        content: c.into(),
    };
    let made = h.clone().call(write("one\ntwo\nthree\n")).await;
    let shown = text(&h, "cat 'new dir'/*").await;
    case(
        "paths with spaces and quotes",
        !made.is_error && shown == "one\ntwo\nthree\n",
        &made.text,
    );
    let edit = ServerCall::Edit {
        path: odd.into(),
        old: "two".into(),
        new: "2 `id`".into(),
        all: false,
    };
    let changed = h.clone().call(edit).await;
    let c = changed
        .change
        .clone()
        .unwrap_or_else(|| panic!("{}", changed.text));
    let back = c.hunks[0].revert_in(&text(&h, "cat 'new dir'/*").await);
    case(
        "read, edit, write with the right diff",
        c.diff.contains(&"-two".to_owned())
            && c.diff.contains(&"+2 `id`".to_owned())
            && back.as_deref() == Ok("one\ntwo\nthree\n"),
        c.diff.join(" "),
    );
    text(&h, "echo four >> 'new dir'/*").await;
    let late = h.clone().call(write("mine")).await;
    let kept = text(&h, "cat 'new dir'/*").await;
    case(
        "a file changed meanwhile is not overwritten",
        late.is_error && late.change.is_none() && kept.ends_with("four\n"),
        late.text,
    );
    let read = |p: &str| ServerCall::Read {
        path: p.into(),
        from: 1,
        lines: 10,
    };
    let secret = h.clone().call(read("/etc/shadow")).await;
    let none = h.clone().call(read("nothing")).await;
    case(
        "no permission gives a clear error",
        secret.is_error && secret.text.contains("ermission denied") && none.is_error,
        secret.text,
    );

    text(
        &h,
        "mkdir -p src/deep .git; echo Needle >src/deep/a.rs; echo Needle >.git/x; echo no >b.rs",
    )
    .await;
    let search = |lines| {
        ServerCall::Search(Search {
            pattern: "need(le|ed)".into(),
            ignore_case: true,
            lines,
            most: 10,
            ..Default::default()
        })
    };
    let files = h.clone().call(search(false)).await.text;
    let lines = h.clone().call(search(true)).await.text;
    let find = |p: &str| ServerCall::Find {
        pattern: p.into(),
        path: String::new(),
    };
    let found = h.clone().call(find("*.rs")).await.text;
    let deep = h.clone().call(find("src/**/*.{rs,py}")).await.text;
    case(
        "search and find files",
        files == "src/deep/a.rs"
            && lines == "src/deep/a.rs:1:Needle"
            && found.lines().count() == 2
            && deep == format!("{dir}/src/deep/a.rs"),
        format!("{lines}; {found}"),
    );

    let long = text(
        &h,
        "echo start; head -c 3000000 /dev/zero | tr '\\0' x; echo; echo end",
    )
    .await;
    case(
        "long output is shortened, start and end kept",
        long.starts_with("start\n") && long.ends_with("end\n") && long.len() < OUTPUT + 200,
        format!("3 MB became {} bytes", long.len()),
    );
}

#[tokio::test]
#[ignore = "needs a test ssh server, see the top of the file"]
async fn everything_ends() {
    let h = host().await;
    let mut call = run("echo begun; sleep 7001 & (setsid sleep 7002 &) ; sleep 7003");
    if let ServerCall::Run { limit, .. } = &mut call {
        *limit = Duration::from_secs(2);
    }
    let over = h.clone().call(call).await;
    let all = [
        gone("sleep 7001", Duration::from_secs(8)).await,
        gone("sleep 7002", Duration::from_secs(8)).await,
        gone("sleep 7003", Duration::from_secs(8)).await,
    ];
    case(
        "a time limit ends the command and its children",
        over.is_error && over.text.starts_with("begun\n[ended") && !all.contains(&None),
        over.text,
    );

    let task = tokio::spawn(
        h.clone()
            .call(run("(setsid nohup sleep 7011 &); sleep 7012")),
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    let runs = text(&h, "ps -eo args 2>/dev/null || ps w").await;
    task.abort();
    let all = (
        gone("sleep 7011", Duration::from_secs(8)).await,
        gone("sleep 7012", Duration::from_secs(8)).await,
    );
    case(
        "stopping ends the command and all its children",
        runs.contains("sleep 7011") && all.0.is_some() && all.1.is_some(),
        format!("gone after {all:?}"),
    );

    let began = Instant::now();
    text(&h, "nohup sleep 9.7021 >/dev/null 2>&1 & echo up").await;
    let quick = began.elapsed() < Duration::from_secs(4);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let runs = text(&h, "ps -eo args 2>/dev/null || ps w").await;
    case(
        "a service started with nohup survives",
        quick && runs.contains("sleep 9.7021"),
        "still there 2 s after its command was over",
    );

    let started = h
        .clone()
        .call(ServerCall::Run {
            command: "echo ready; sleep 7031".into(),
            limit: Duration::ZERO,
            background: true,
        })
        .await;
    let look = |wait| ServerCall::Output {
        id: "shell-1".into(),
        wait: Duration::from_millis(wait),
    };
    tokio::time::sleep(Duration::from_secs(2)).await;
    let first = h.clone().call(look(0)).await.text;
    let kill = ServerCall::Kill {
        id: "shell-1".into(),
    };
    h.clone().call(kill).await;
    let over = gone("sleep 7031", Duration::from_secs(8)).await;
    case(
        "background command: output and stop",
        started.text.contains("shell-1") && first == "ready\n[still running]" && over.is_some(),
        first,
    );
}

/// How a call in progress and the next one end when `off` is run, and when what it started is gone
/// after `on`.
async fn broken(off: &str, on: &str, before: impl Fn() -> bool) -> (ServerAnswer, Duration, bool) {
    let h = host().await;
    let task = tokio::spawn(
        h.clone()
            .call(run("echo begun; (setsid sleep 7041 &); sleep 7042")),
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    sh(off);
    let began = Instant::now();
    let answer = tokio::time::timeout(Duration::from_secs(60), task).await;
    let told = began.elapsed();
    let ended = before();
    sh(on);
    (answer.expect("it is told").unwrap(), told, ended)
}

#[tokio::test]
#[ignore = "needs a test ssh server that can be cut off, see the top of the file"]
async fn a_broken_connection() {
    // Looked at past the connection.
    let left = || {
        let out = Command::new("sh")
            .args(["-c", &var("SENNIT_TEST_PS")])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains("sleep 704")
    };
    let cut = || {
        let began = Instant::now();
        while left() && began.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(500));
        }
        !left()
    };
    let (answer, told, ended) = broken("SENNIT_TEST_CUT", "SENNIT_TEST_JOIN", cut).await;
    case(
        "network cut: the caller is told",
        answer.is_error && answer.text.starts_with(LOST) && answer.text.contains("begun"),
        format!("after {} s: {}", told.as_secs(), answer.text),
    );
    case(
        "network cut: the server ends the command itself",
        ended,
        "nothing left there, while it was still cut off",
    );
    // The old connection hangs: as when the user reconnects.
    let _ = session().disconnect().await;
    let (answer, told, _) = broken("SENNIT_TEST_FREEZE", "SENNIT_TEST_THAW", || true).await;
    let over = gone("sleep 7042", Duration::from_secs(40)).await;
    case(
        "frozen server: the caller is told",
        answer.text.starts_with(LOST) && over.is_some(),
        format!(
            "after {} s, and the old command ended once it was back",
            told.as_secs()
        ),
    );
}

#[tokio::test]
#[ignore = "needs a test ssh server, see the top of the file"]
async fn another_kind_of_server() {
    let h = host().await;
    let name = var("SENNIT_TEST_KIND");
    let said = text(&h, "echo \"it's\" $((1+1)); pwd").await;
    let made = ServerCall::Write {
        path: "k/a b".into(),
        content: "x\n".into(),
    };
    let made = h.clone().call(made).await;
    let find = ServerCall::Find {
        pattern: "a*".into(),
        path: String::new(),
    };
    let found = h.clone().call(find).await.text;
    let dir = var("SENNIT_TEST_DIR");
    let task = tokio::spawn(h.clone().call(run("(setsid sleep 7051 &); sleep 7052")));
    tokio::time::sleep(Duration::from_secs(2)).await;
    task.abort();
    let over = gone("sleep 7051", Duration::from_secs(8)).await;
    case(
        &name,
        said == format!("it's 2\n{dir}\n")
            && !made.is_error
            && found == format!("{dir}/k/a b")
            && over.is_some(),
        format!("{said} {found} {over:?} {}", made.text),
    );
}
