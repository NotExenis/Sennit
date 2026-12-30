//! Plays the app, the guard and the programs in `tests/process.rs`. The last argument is always
//! a port of the test. Every process connects to it and stays connected, so the test sees when
//! one is gone, without looking up process ids. When the test is gone, all of them end.
use panes::{guard, FromProgram, Program, Start, ToProgram};
use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [mode, .., port] = &args[..] else {
        panic!("needs a mode and a port");
    };
    if mode.starts_with("locked") {
        return locked(&args);
    }
    let mode = if mode == guard::GUARD_ARG {
        "guard"
    } else {
        mode
    };
    let mut test = TcpStream::connect(("127.0.0.1", port.parse().unwrap())).unwrap();
    writeln!(test, "{mode}").unwrap();
    // The test knows it now, so it can end at any time.
    test.read_exact(&mut [0]).unwrap();
    let mut watched = test.try_clone().unwrap();
    std::thread::spawn(move || {
        let _ = watched.read(&mut [0]);
        std::process::exit(99);
    });
    match mode {
        "guard" => std::process::exit(guard::run(std::env::args_os().skip(2))),
        "code" => {
            say(&log("last words"));
            eprint!("no line end");
            std::process::exit(3);
        }
        "crash" => std::process::abort(),
        "polite" => {
            for line in std::io::stdin().lock().lines() {
                let line = line.unwrap();
                say(&log(&line));
                if line == r#"{"type":"bye"}"# {
                    return;
                }
            }
        }
        // Reads, but does not care about `bye` or the end of its input.
        "stubborn" => {
            say(&log("here"));
            for _ in std::io::stdin().lock().lines() {}
            sleep()
        }
        "deaf" => {
            say(&log("here"));
            sleep()
        }
        // The test counts the bytes on its connection.
        "flood" => loop {
            say(&log(&"a".repeat(64 * 1024)));
            test.write_all(b".").unwrap();
        },
        "broken" => {
            println!("Traceback, by accident");
            sleep()
        }
        // A frame without a size. Its bytes look like lines.
        "unusable" => {
            print!("{{\"type\":\"frame\",\"seq\":7,\"bytes\":3}}\n\n{{\n");
            say(&log("goes on"));
        }
        "errors" => {
            let mut err = std::io::stderr().lock();
            err.write_all(b"not \xff text\n").unwrap();
            err.write_all(&[b'x'; 100_000]).unwrap();
        }
        // Far more than a pipe holds; then tells the test that it got through.
        "noisy" => {
            let mut err = std::io::stderr().lock();
            for i in 0..20_000 {
                err.write_all(b"\xff\xfe line ").unwrap();
                writeln!(err, "{i}").unwrap();
            }
            test.write_all(b".").unwrap();
            sleep()
        }
        "parent" => {
            start_other("child", port);
            say(&log("here"));
            sleep()
        }
        "leaves-child" => {
            start_other("child", port);
        }
        "variables" => {
            let has = |name| std::env::var_os(name).is_some();
            say(&log(&format!(
                "{} {}",
                has("ANTHROPIC_API_KEY"),
                has("PANES_TEST")
            )));
        }
        "child" | "bystander" => {
            println!("here");
            sleep()
        }
        // Started before and by the app itself, so not to be ended with the program.
        "app" => {
            start_other("bystander", port);
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let _program = runtime.block_on(start("parent", port));
            sleep()
        }
        "app-quits" => {
            start_other("bystander", port);
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let _programs = runtime.block_on(async {
                [
                    start("parent", port).await,
                    start("deaf", port).await,
                    start("polite", port).await,
                ]
            });
            // The test knows all of them by now.
            let begin = Instant::now();
            panes::end_all();
            println!("{}", begin.elapsed().as_millis());
            sleep()
        }
        _ => panic!("what is {mode}?"),
    }
}

/// For `tests/lock.rs`: tells what it can do, and answers one call of a tool.
fn locked(args: &[String]) {
    let [mode, root, udp, tcp] = args else {
        panic!("needs a mode, a folder and two ports");
    };
    let yes = |can| if can { "yes" } else { "no" };
    let address =
        |port: &str| -> std::net::SocketAddr { format!("127.0.0.1:{port}").parse().unwrap() };
    let connected = TcpStream::connect_timeout(&address(tcp), Duration::from_secs(1)).is_ok();
    // On Windows it may look sent, and is dropped: the test looks for it.
    let _ = std::net::UdpSocket::bind("127.0.0.1:0").and_then(|s| s.send_to(b"x", address(udp)));
    let network = format!("tcp:{}", yes(connected));
    if mode == "locked-child" {
        return print!("{network}");
    }
    say(&log(&network));
    let files = ["read", "write", "closed"].map(|name| {
        let folder = std::path::Path::new(root).join(name);
        let reads = std::fs::read(folder.join("there")).is_ok();
        let writes = std::fs::write(folder.join("new"), "x").is_ok();
        format!("{name}:{},{}", yes(reads), yes(writes))
    });
    say(&log(&files.join(" ")));
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["locked-child", root, udp, tcp])
        // Not `null`, which some versions of Windows refuse there.
        .stdin(Stdio::piped())
        .output()
        .unwrap();
    say(&log(&format!(
        "child {}",
        String::from_utf8_lossy(&child.stdout)
    )));
    say(&log("done"));
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        if line.contains(r#""type":"call""#) {
            let text = r#"{"content":[{"type":"text","text":"hello from inside"}]}"#;
            println!(r#"{{"type":"answer","id":1,"bytes":{}}}"#, text.len());
            print!("{text}");
            std::io::stdout().flush().unwrap();
        }
    }
}

fn sleep() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(60));
    }
}

fn log(text: &str) -> FromProgram {
    FromProgram::Log { text: text.into() }
}

fn say(message: &FromProgram) {
    let mut line = serde_json::to_vec(message).unwrap();
    line.push(b'\n');
    let mut out = std::io::stdout().lock();
    out.write_all(&line).unwrap();
    out.flush().unwrap();
}

/// Starts another process of these, and waits until the test knows it.
// Whoever starts it may be gone first; that is what the tests are about.
#[allow(clippy::zombie_processes)]
fn start_other(mode: &str, port: &str) {
    let mut other = Command::new(std::env::current_exe().unwrap())
        .args([mode, port])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut out = other.stdout.take().unwrap();
    out.read_exact(&mut [0]).unwrap();
}

/// Starts a program as the app does, and waits for its first message.
async fn start(mode: &str, port: &str) -> (Program, tokio::sync::mpsc::Receiver<panes::Event>) {
    let exe = std::env::current_exe().unwrap();
    let start = Start {
        env: Vec::new(),
        command: vec![exe.to_str().unwrap().into(), mode.into(), port.into()],
        folder: std::env::temp_dir(),
        hello: ToProgram::Shown,
        lock: None,
        tools: None,
    };
    let (program, mut events) = panes::start(start).unwrap();
    events.recv().await.unwrap();
    (program, events)
}
