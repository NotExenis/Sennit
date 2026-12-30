//! Programs that end, crash, hang and flood, and that nothing of them is left. The processes are
//! those of `tests/program/program.rs`; each keeps a connection to the test open while it lives.
use panes::{Error, Event, FromProgram, Program, Start, ToProgram};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::Receiver;
use tokio::time::{sleep, timeout, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_panes-test-program");
/// More than anything here needs, also on a busy computer.
const LONG: Duration = Duration::from_secs(20);

struct Test {
    listener: TcpListener,
    /// The processes that connected, by the part they play.
    processes: Vec<(String, BufReader<TcpStream>)>,
}

impl Test {
    async fn new() -> Self {
        Self {
            listener: TcpListener::bind("127.0.0.1:0").await.unwrap(),
            processes: Vec::new(),
        }
    }

    fn port(&self) -> String {
        self.listener.local_addr().unwrap().port().to_string()
    }

    fn start(&self, mode: &str) -> (Program, Receiver<Event>) {
        start(&[EXE, mode, &self.port()]).unwrap()
    }

    /// Waits until exactly these processes have connected.
    async fn has(&mut self, mut names: Vec<&str>) {
        while self.processes.len() < names.len() {
            let accepted = timeout(LONG, self.listener.accept()).await;
            let (stream, _) = accepted.expect("a process is missing").unwrap();
            let mut stream = BufReader::new(stream);
            let mut name = String::new();
            stream.read_line(&mut name).await.unwrap();
            stream.write_all(b".").await.unwrap();
            self.processes.push((name.trim().to_string(), stream));
        }
        let mut there: Vec<_> = self.processes.iter().map(|(n, _)| n.as_str()).collect();
        there.sort();
        names.sort();
        assert_eq!(there, names);
    }

    /// Waits until all processes are gone.
    async fn all_gone(&mut self) {
        for (name, mut stream) in self.processes.drain(..) {
            // An error is a connection that was cut.
            let end = async { while stream.read(&mut [0; 1024]).await.is_ok_and(|n| n > 0) {} };
            let gone = timeout(LONG, end).await;
            gone.unwrap_or_else(|_| panic!("{name} is still there"));
        }
    }

    /// Takes a process out of the list, after checking that it is still there.
    async fn still_there(&mut self, name: &str) -> BufReader<TcpStream> {
        let at = self.processes.iter().position(|(n, _)| n == name).unwrap();
        let (_, mut stream) = self.processes.remove(at);
        let read = timeout(Duration::from_millis(700), stream.read(&mut [0])).await;
        assert!(read.is_err(), "{name} was ended too");
        stream
    }
}

fn start(command: &[&str]) -> Result<(Program, Receiver<Event>), Error> {
    let start = Start {
        env: Vec::new(),
        command: command.iter().map(|s| s.to_string()).collect(),
        folder: std::env::temp_dir(),
        hello: ToProgram::Shown,
        lock: None,
        tools: None,
    };
    panes::process::start_with_guard(start, Path::new(EXE))
}

async fn next(events: &mut Receiver<Event>) -> Event {
    let event = timeout(LONG, events.recv()).await;
    event.expect("no event").expect("no last event")
}

/// The messages and lines on stderr until the end, and the reason for it.
async fn rest(events: &mut Receiver<Event>) -> (Vec<String>, Vec<String>, String) {
    let (mut messages, mut log) = (Vec::new(), Vec::new());
    loop {
        match next(events).await {
            Event::Message(FromProgram::Log { text }, _) => messages.push(text),
            Event::Log(line) if line.is_empty() => {}
            Event::Log(line) => log.push(line),
            Event::Exited(why) => {
                assert!(events.recv().await.is_none());
                return (messages, log, why);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}

#[tokio::test]
async fn an_end_comes_with_its_code_after_the_last_output() {
    let mut test = Test::new().await;
    let (program, mut events) = test.start("code");
    test.has(vec!["guard", "code"]).await;
    let (messages, log, why) = rest(&mut events).await;
    assert_eq!(messages, ["last words"]);
    assert_eq!(log, ["no line end"]);
    assert_eq!(why, "The program ended with code 3.");
    assert!(!program.send(&ToProgram::Shown));
    test.all_gone().await;
}

#[tokio::test]
async fn a_crash_is_named() {
    let mut test = Test::new().await;
    let (_program, mut events) = test.start("crash");
    test.has(vec!["guard", "crash"]).await;
    let (_, _, why) = rest(&mut events).await;
    let expected = if cfg!(windows) {
        "The program crashed (0x"
    } else {
        "The program was ended by signal "
    };
    assert!(why.starts_with(expected), "{why}");
    test.all_gone().await;
}

#[tokio::test]
async fn what_cannot_be_started_says_why() {
    let mut test = Test::new().await;
    let port = test.port();
    let (_program, mut events) = start(&["not-installed-xyz", &port]).unwrap();
    test.has(vec!["guard"]).await;
    let (_, _, why) = rest(&mut events).await;
    assert_eq!(why, "not-installed-xyz was not found.");

    let file = std::env::temp_dir().join(format!("panes-not-a-program-{}.exe", std::process::id()));
    std::fs::write(&file, "just text").unwrap();
    let file = file.to_str().unwrap();
    let (_program, mut events) = start(&[file, &port]).unwrap();
    test.has(vec!["guard", "guard"]).await;
    let (_, _, why) = rest(&mut events).await;
    std::fs::remove_file(file).unwrap();
    assert_eq!(why, format!("{file} is not executable."));

    assert!(matches!(start(&[]), Err(Error::NoCommand)));
    let relative = start(&["./tool", &port]);
    assert!(matches!(relative, Err(Error::RelativePath(_))));
    let nowhere = Start {
        env: Vec::new(),
        command: vec![EXE.into()],
        folder: std::env::temp_dir().join("not-a-folder-xyz"),
        hello: ToProgram::Shown,
        lock: None,
        tools: None,
    };
    assert!(matches!(panes::start(nowhere), Err(Error::NoFolder(_))));
}

#[tokio::test]
async fn stopping_lets_the_program_finish() {
    let mut test = Test::new().await;
    let (program, mut events) = test.start("polite");
    test.has(vec!["guard", "polite"]).await;
    let begin = Instant::now();
    program.stop();
    let (messages, _, why) = rest(&mut events).await;
    assert_eq!(messages[0], r#"{"type":"shown"}"#);
    assert_eq!(why, "The program ended.");
    assert!(begin.elapsed() < Duration::from_millis(1900));
    test.all_gone().await;
}

#[tokio::test]
async fn a_program_that_ignores_bye_is_ended_after_2_seconds() {
    for mode in ["stubborn", "deaf"] {
        let mut test = Test::new().await;
        let (program, mut events) = test.start(mode);
        test.has(vec!["guard", mode]).await;
        let begin = Instant::now();
        program.stop();
        let (_, _, why) = rest(&mut events).await;
        assert_eq!(why, "The program was stopped.");
        assert!(begin.elapsed() >= Duration::from_millis(1900));
        test.all_gone().await;
    }
}

#[tokio::test]
async fn a_dropped_program_hears_bye_too() {
    let mut test = Test::new().await;
    let (program, mut events) = test.start("polite");
    test.has(vec!["guard", "polite"]).await;
    // It is running and reads.
    next(&mut events).await;
    drop(program);
    let (_, _, why) = rest(&mut events).await;
    assert_eq!(why, "The program ended.");
    test.all_gone().await;
}

#[tokio::test]
async fn stopping_works_when_nobody_takes_the_events() {
    let mut test = Test::new().await;
    let (program, events) = test.start("polite");
    test.has(vec!["guard", "polite"]).await;
    let begin = Instant::now();
    program.stop();
    drop(events);
    test.all_gone().await;
    assert!(begin.elapsed() < Duration::from_millis(1900));
}

#[tokio::test]
async fn a_program_that_never_reads_does_not_hold_up_the_app() {
    let mut test = Test::new().await;
    let (program, _events) = test.start("deaf");
    test.has(vec!["guard", "deaf"]).await;
    let text = ToProgram::Text {
        text: "a".repeat(100_000),
    };
    let begin = Instant::now();
    let taken = (0..1000).filter(|_| program.send(&text)).count();
    assert!((40..60).contains(&taken), "{taken}");
    assert!(begin.elapsed() < Duration::from_secs(5));
    drop(program);
    test.all_gone().await;
}

#[tokio::test]
async fn a_flood_has_to_wait_and_can_be_stopped() {
    let mut test = Test::new().await;
    let (program, mut events) = test.start("flood");
    test.has(vec!["guard", "flood"]).await;
    sleep(Duration::from_millis(500)).await;
    let mut sent = [0; 10_000];
    let at = test.processes.iter().position(|(n, _)| n == "flood");
    let stream = &mut test.processes[at.unwrap()].1;
    let mut count = stream.read(&mut sent).await.unwrap();
    while let Ok(more) = timeout(Duration::from_millis(100), stream.read(&mut sent)).await {
        count += more.unwrap();
        assert!(count < 100, "it does not wait");
    }
    for _ in 0..1000 {
        assert!(matches!(next(&mut events).await, Event::Message(..)));
    }
    program.stop();
    let (_, _, why) = rest(&mut events).await;
    assert_eq!(why, "The program was stopped.");
    test.all_gone().await;
}

#[tokio::test]
async fn output_that_is_no_message_ends_the_program() {
    let mut test = Test::new().await;
    let (_program, mut events) = test.start("broken");
    test.has(vec!["guard", "broken"]).await;
    let (_, _, why) = rest(&mut events).await;
    assert!(why.starts_with("The program was stopped: "), "{why}");
    test.all_gone().await;
}

#[tokio::test]
async fn a_message_that_is_not_usable_is_told_and_the_next_one_arrives() {
    let mut test = Test::new().await;
    let (_program, mut events) = test.start("unusable");
    test.has(vec!["guard", "unusable"]).await;
    let Event::Unusable { why, line, seq } = next(&mut events).await else {
        panic!("not told");
    };
    assert!(!why.is_empty());
    assert!(line.starts_with(r#"{"type":"frame""#), "{line}");
    assert_eq!(seq, Some(7));
    let (messages, _, why) = rest(&mut events).await;
    assert_eq!(messages, ["goes on"]);
    assert_eq!(why, "The program ended.");
    test.all_gone().await;
}

#[tokio::test]
async fn any_output_on_stderr_is_logged_in_short_lines() {
    let mut test = Test::new().await;
    let (_program, mut events) = test.start("errors");
    test.has(vec!["guard", "errors"]).await;
    let (_, log, why) = rest(&mut events).await;
    assert_eq!(log[0], "not \u{fffd} text");
    assert!(log.iter().all(|line| line.len() <= 8 * 1024));
    assert_eq!(log[1..].iter().map(String::len).sum::<usize>(), 100_000);
    assert_eq!(why, "The program ended.");
    test.all_gone().await;
}

#[tokio::test]
async fn a_log_that_nobody_takes_does_not_block_the_program() {
    for taken_later in [true, false] {
        let mut test = Test::new().await;
        let (program, events) = test.start("noisy");
        let mut events = taken_later.then_some(events);
        test.has(vec!["guard", "noisy"]).await;
        let at = test.processes.iter().position(|(n, _)| n == "noisy");
        let through = &mut test.processes[at.unwrap()].1;
        let through = timeout(LONG, through.read_exact(&mut [0])).await;
        through.expect("it is blocked").unwrap();
        program.stop();
        if let Some(events) = &mut events {
            let (_, log, _) = rest(events).await;
            // What was still in the pipe comes on top.
            assert!((1000..10_000).contains(&log.len()), "{}", log.len());
            assert_eq!(log.last().unwrap(), "\u{fffd}\u{fffd} line 19999");
        }
        test.all_gone().await;
    }
}

#[tokio::test]
async fn what_the_program_started_ends_with_it() {
    let mut test = Test::new().await;
    let (_program, mut events) = test.start("leaves-child");
    test.has(vec!["guard", "leaves-child", "child"]).await;
    let (_, _, why) = rest(&mut events).await;
    assert_eq!(why, "The program ended.");
    test.all_gone().await;
}

#[tokio::test]
async fn dropping_it_ends_the_program_and_its_children() {
    let mut test = Test::new().await;
    let (program, _events) = test.start("parent");
    test.has(vec!["guard", "parent", "child"]).await;
    drop(program);
    test.all_gone().await;
}

#[tokio::test]
async fn logins_are_not_passed_on() {
    // Only this test looks at them.
    std::env::set_var("ANTHROPIC_API_KEY", "x");
    std::env::set_var("PANES_TEST", "x");
    let mut test = Test::new().await;
    let (_program, mut events) = test.start("variables");
    test.has(vec!["guard", "variables"]).await;
    assert_eq!(rest(&mut events).await.0, ["false true"]);
}

/// Started by the test as the app would be, not through a guard.
fn app(test: &Test, mode: &str) -> tokio::process::Child {
    let mut app = tokio::process::Command::new(EXE);
    app.args([mode, &test.port()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    app.spawn().unwrap()
}

#[tokio::test]
async fn nothing_is_left_when_the_app_is_killed_but_nothing_else_is_ended() {
    let mut test = Test::new().await;
    let mut app = app(&test, "app");
    test.has(vec!["app", "bystander", "guard", "parent", "child"])
        .await;
    app.kill().await.unwrap();
    // On Windows the bystander may have inherited its connection, which then stays open.
    test.processes.retain(|(name, _)| name != "app");
    let bystander = test.still_there("bystander").await;
    test.all_gone().await;
    drop(bystander);
}

#[tokio::test]
async fn quitting_ends_all_programs_in_time() {
    let mut test = Test::new().await;
    let mut app = app(&test, "app-quits");
    test.has(vec![
        "app-quits",
        "bystander",
        "guard",
        "parent",
        "child",
        "guard",
        "deaf",
        "guard",
        "polite",
    ])
    .await;
    let mut lines = BufReader::new(app.stdout.take().unwrap()).lines();
    let took = timeout(LONG, lines.next_line()).await.unwrap().unwrap();
    let took: u64 = took.unwrap().parse().unwrap();
    // The app itself is still there, so it was not the guards that noticed.
    let app_stream = test.still_there("app-quits").await;
    let bystander = test.still_there("bystander").await;
    test.all_gone().await;
    println!("end_all took {took} ms");
    assert!(took < 190, "{took} ms");
    drop((app_stream, bystander));
}
