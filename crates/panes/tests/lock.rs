//! A program that is locked in: no network, also not for what it starts, only its folders, and
//! tools for the agent all the same.
use panes::{lock, Event, FromProgram, Lock, Start, ToProgram, Tools};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const EXE: &str = env!("CARGO_BIN_EXE_panes-test-program");
const LONG: Duration = Duration::from_secs(30);

/// Folders for one test, gone at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("pane-locked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for name in ["program", "read", "write", "closed"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            std::fs::write(dir.join(name).join("there"), "x").unwrap();
        }
        Self(dir)
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn a_locked_program_has_no_network_and_only_its_folders() {
    let scratch = Scratch::new();
    // Not in the folder of the build, which would be opened to it.
    let exe = scratch
        .at("program")
        .join(Path::new(EXE).file_name().unwrap());
    std::fs::copy(EXE, &exe).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let (tcp_port, udp_port) = (
        listener.local_addr().unwrap().port().to_string(),
        udp.local_addr().unwrap().port().to_string(),
    );
    let command = [
        exe.to_str().unwrap(),
        "locked",
        scratch.0.to_str().unwrap(),
        &udp_port,
        &tcp_port,
    ];
    let tools = Tools::start().unwrap();
    let start = Start {
        command: command.iter().map(|s| s.to_string()).collect(),
        folder: scratch.at("read"),
        env: Vec::new(),
        hello: ToProgram::Shown,
        lock: Some(Lock {
            // A folder can be there twice, written differently, or gone.
            read: vec![
                scratch.at("gone"),
                scratch.at("read"),
                scratch.at("read"),
                scratch
                    .at("read")
                    .to_string_lossy()
                    .replace('\\', "/")
                    .into(),
            ],
            write: vec![scratch.at("write")],
        }),
        tools: Some(tools.clone()),
    };
    // The guard of these tests connects, and is let go on; it is not locked in.
    let guard = async {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut name = [0; 6];
        stream.read_exact(&mut name).await.unwrap();
        assert_eq!(&name, b"guard\n");
        stream.write_all(b".").await.unwrap();
        stream
    };
    let (program, mut events) = panes::process::start_with_guard(start, Path::new(EXE)).unwrap();
    let _guard = tokio::time::timeout(LONG, guard).await.unwrap();
    let mut said = Vec::new();
    while said.last().map(String::as_str) != Some("done") {
        match tokio::time::timeout(LONG, events.recv()).await.unwrap() {
            Some(Event::Message(FromProgram::Log { text }, _)) => said.push(text),
            Some(Event::Log(line)) if line.is_empty() => {}
            Some(Event::Log(line)) => eprintln!("log: {line}"),
            other => panic!("{other:?} after {said:?}"),
        }
    }
    let files = if lock::LIMITS_FILES {
        "read:yes,no write:yes,yes closed:no,no"
    } else {
        "read:yes,yes write:yes,yes closed:yes,yes"
    };
    let none = "tcp:no";
    assert_eq!(said, [none, files, &format!("child {none}"), "done"]);
    let nobody = tokio::time::timeout(Duration::from_millis(300), listener.accept()).await;
    assert!(nobody.is_err());
    assert!(udp.try_recv(&mut [0; 9]).is_err());

    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"hi"}}"#;
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{0}\r\nAuthorization: Bearer {1}\r\n\
         Content-Type: application/json\r\nConnection: close\r\nContent-Length: {2}\r\n\r\n{body}",
        tools.port(),
        tools.token(),
        body.len()
    );
    let mut agent = tokio::net::TcpStream::connect(("127.0.0.1", tools.port()))
        .await
        .unwrap();
    agent.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    let read = agent.read_to_string(&mut answer);
    tokio::time::timeout(LONG, read).await.unwrap().unwrap();
    assert!(answer.contains("hello from inside"), "{answer}");
    program.stop();
    while tokio::time::timeout(LONG, events.recv())
        .await
        .unwrap()
        .is_some()
    {}
}
