//! The tools of a program for the agent: an MCP server over HTTP, on this computer only. The app
//! answers it, and passes what is about the tools themselves to the program as messages. So the
//! program needs no network for them.
//!
//! It speaks the current protocol, in which every request stands for itself, and the ones before
//! it, which start with `initialize`: <https://modelcontextprotocol.io/specification/2026-07-28>
use crate::messages::ToProgram;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Body, Frame, Incoming};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 2] = ["2025-11-25", "2025-06-18"];
const META: &str = "io.modelcontextprotocol/";
const PATH: &str = "/mcp";
const MAX_REQUEST: usize = 8 * 1024 * 1024;
/// A tool that takes longer gets its answer as a stream, kept open with a comment now and then:
/// clients give up on a request that stays silent.
const SILENT: Duration = Duration::from_secs(5);
const KEEP_ALIVE: Duration = Duration::from_secs(15);
const ABOUT: &str =
    "This program fills a pane of the Sennit editor. `look` shows what the user sees there.";
const GONE: &str = "The program in the pane is not running.";

type Send = Box<dyn Fn(&ToProgram) -> bool + std::marker::Send>;

/// The server for one program of the list. It stays when the program is started again, so that a
/// run that knows it can go on.
pub struct Tools {
    port: u16,
    token: String,
    program: Mutex<Program>,
}

/// The program that runs now.
#[derive(Default)]
struct Program {
    /// Counts the programs, and tells them apart.
    number: u64,
    send: Option<Send>,
    /// Who waits for which answer.
    waiting: HashMap<u64, oneshot::Sender<Value>>,
    last: u64,
}

impl Tools {
    /// Starts to listen. Must be called inside a tokio runtime.
    pub fn start() -> std::io::Result<Arc<Self>> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let tools = Arc::new(Self {
            port: listener.local_addr()?.port(),
            token: crate::token::new()?,
            program: Mutex::default(),
        });
        let listener = tokio::net::TcpListener::from_std(listener)?;
        // Not kept alive by its own task: it ends when the app lets go of it.
        let server = Arc::downgrade(&tools);
        tokio::spawn(async move {
            loop {
                let accepted = tokio::time::timeout(KEEP_ALIVE, listener.accept()).await;
                let Some(tools) = server.upgrade() else {
                    return;
                };
                let Ok(Ok((stream, _))) = accepted else {
                    // Also when there are too many connections: not at full speed then.
                    drop(tools);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    continue;
                };
                tokio::spawn(async move {
                    let answer = |request| {
                        let tools = tools.clone();
                        async move { Ok::<_, Infallible>(tools.respond(request).await) }
                    };
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), hyper::service::service_fn(answer))
                        .await;
                });
            }
        });
        Ok(tools)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// What a client has to know. Never on a command line or in a log.
    pub fn token(&self) -> &str {
        &self.token
    }

    fn program(&self) -> MutexGuard<'_, Program> {
        self.program.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// From now on `send` reaches the program. Returns its number.
    pub(crate) fn connect(&self, send: Send) -> u64 {
        let mut program = self.program();
        program.number += 1;
        program.send = Some(send);
        program.waiting.clear();
        program.number
    }

    /// The program with this number ended. Who waits for it is told.
    pub(crate) fn disconnect(&self, number: u64) {
        let mut program = self.program();
        if program.number == number {
            program.send = None;
            program.waiting.clear();
        }
    }

    /// An answer of the program with this number.
    pub(crate) fn answered(&self, number: u64, id: u64, answer: &[u8]) {
        let mut program = self.program();
        if program.number != number {
            return;
        }
        if let Some(waits) = program.waiting.remove(&id) {
            let answer = serde_json::from_slice(answer);
            let _ = waits.send(answer.unwrap_or_else(|e| json!({ "error": format!("{e}") })));
        }
    }

    /// Asks the program, and waits as long as it runs.
    async fn ask(&self, question: impl FnOnce(u64) -> ToProgram) -> Result<Value, Problem> {
        let answer = {
            let mut program = self.program();
            program.last += 1;
            let id = program.last;
            let (waits, answer) = oneshot::channel();
            // Of clients that went away.
            program.waiting.retain(|_, w| !w.is_closed());
            let sent = program.send.as_ref().is_some_and(|s| s(&question(id)));
            if !sent {
                return Err(Problem::new(-32000, GONE));
            }
            program.waiting.insert(id, waits);
            answer
        };
        let answer = answer.await.map_err(|_| Problem::new(-32000, GONE))?;
        match answer.get("error") {
            Some(e) => Err(Problem::new(
                -32602,
                e.as_str().unwrap_or("The program failed."),
            )),
            None => Ok(answer),
        }
    }

    async fn respond(self: Arc<Self>, request: Request<Incoming>) -> Response<Content> {
        let (head, body) = request.into_parts();
        if let Err(refused) = self.check_sender(&head.method, head.uri.path(), &head.headers) {
            return refused;
        }
        let body = match Limited::new(body, MAX_REQUEST).collect().await {
            Ok(body) => body.to_bytes(),
            Err(_) => return refuse(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large."),
        };
        let mut id = None;
        match self.answer(&head.headers, &body, &mut id).await {
            Ok(response) => response,
            Err(problem) => {
                let mut answer = json!({"jsonrpc": "2.0", "error": problem.error});
                if let Some(id) = id {
                    answer["id"] = id;
                }
                response(problem.status, "application/json", answer.to_string())
            }
        }
    }

    /// Keeps out web pages (also those that point a name at this computer) and other programs.
    fn check_sender(
        &self,
        method: &Method,
        path: &str,
        headers: &HeaderMap,
    ) -> Result<(), Response<Content>> {
        let hosts = [
            format!("127.0.0.1:{}", self.port),
            format!("localhost:{}", self.port),
        ];
        let is = |name, wanted: &dyn Fn(&str) -> bool| only(headers, name).is_some_and(wanted);
        if !is(header::HOST, &|h| {
            hosts.iter().any(|x| x.eq_ignore_ascii_case(h))
        }) {
            return Err(refuse(StatusCode::FORBIDDEN, "Wrong Host."));
        }
        let from_here = |origin: &str| {
            let host = origin.strip_prefix("http://");
            host.is_some_and(|h| hosts.iter().any(|x| x == h))
        };
        if headers.contains_key(header::ORIGIN) && !is(header::ORIGIN, &from_here) {
            return Err(refuse(StatusCode::FORBIDDEN, "Wrong Origin."));
        }
        let right = |sent: &str| {
            let sent = sent.strip_prefix("Bearer ");
            sent.is_some_and(|s| same(s.as_bytes(), self.token.as_bytes()))
        };
        if !is(header::AUTHORIZATION, &right) {
            let mut no = refuse(StatusCode::UNAUTHORIZED, "Wrong token.");
            let bearer = HeaderValue::from_static("Bearer");
            no.headers_mut().insert(header::WWW_AUTHENTICATE, bearer);
            return Err(no);
        }
        if path != PATH {
            return Err(refuse(StatusCode::NOT_FOUND, "The tools are at /mcp."));
        }
        if method != Method::POST {
            let mut no = refuse(StatusCode::METHOD_NOT_ALLOWED, "Only POST.");
            let post = HeaderValue::from_static("POST");
            no.headers_mut().insert(header::ALLOW, post);
            return Err(no);
        }
        let json = |kind: &str| kind.split(';').next() == Some("application/json");
        if !is(header::CONTENT_TYPE, &json) {
            let text = "The request has to be JSON.";
            return Err(refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, text));
        }
        Ok(())
    }

    /// `id` is set as soon as it is known, for the answer to a request that is wrong.
    async fn answer(
        self: &Arc<Self>,
        headers: &HeaderMap,
        body: &[u8],
        id: &mut Option<Value>,
    ) -> Result<Response<Content>, Problem> {
        let bad = |code, text: &str| Problem::new(code, text).status(StatusCode::BAD_REQUEST);
        let message: Value = serde_json::from_slice(body).map_err(|_| bad(-32700, "Not JSON"))?;
        let Some(message) = message
            .as_object()
            .filter(|m| m.get("jsonrpc") == Some(&json!("2.0")))
        else {
            return Err(bad(-32600, "Not a single JSON-RPC message"));
        };
        let (Some(method), Some(number)) = (message.get("method"), message.get("id")) else {
            // Notifications, and answers to questions this server never asks.
            return Ok(response(StatusCode::ACCEPTED, "", String::new()));
        };
        *id = (number.is_string() || number.is_i64() || number.is_u64()).then(|| number.clone());
        let none = Map::new();
        let params = match message.get("params") {
            None => Some(&none),
            Some(params) => params.as_object(),
        };
        let (Some(id), Some(method), Some(params)) = (&*id, method.as_str(), params) else {
            return Err(bad(-32600, "Not a valid request"));
        };
        let modern = check_version(headers, method, params)?;
        let reply = Reply {
            id: id.clone(),
            modern,
        };
        let text = |s: &str| params.get(s).and_then(Value::as_str);
        let can = json!({"capabilities": {"tools": {}}, "instructions": ABOUT});
        let result = match method {
            "tools/call" => {
                let Some(name) = text("name") else {
                    return Err(Problem::new(-32602, "name has to be a text"));
                };
                let arguments = match params.get("arguments") {
                    None | Some(Value::Null) => Map::new(),
                    Some(Value::Object(arguments)) => arguments.clone(),
                    Some(_) => {
                        return Err(Problem::new(-32602, "arguments has to be an object"));
                    }
                };
                let accepts = headers.get(header::ACCEPT).and_then(|a| a.to_str().ok());
                let stream = accepts.is_some_and(|a| a.contains("text/event-stream"));
                return self.call(name.into(), arguments, stream, reply).await;
            }
            "tools/list" => {
                let answer = self.ask(|id| ToProgram::ListTools { id }).await?;
                let tools = answer.get("tools").filter(|t| t.is_array());
                json!({"tools": tools.unwrap_or(&json!([]))})
            }
            "server/discover" if modern => {
                let versions: Vec<_> = [MODERN].into_iter().chain(LEGACY).collect();
                with(can, json!({"supportedVersions": versions}))
            }
            "initialize" if !modern => {
                let asked = text("protocolVersion").filter(|v| LEGACY.contains(v));
                let version =
                    json!({"protocolVersion": asked.unwrap_or(LEGACY[0]), "serverInfo": about()});
                with(can, version)
            }
            "ping" if !modern => json!({}),
            _ => {
                let unknown = Problem::new(-32601, &format!("Method not found: {method}"));
                return Err(match modern {
                    true => unknown.status(StatusCode::NOT_FOUND),
                    false => unknown,
                });
            }
        };
        let fresh = json!({"ttlMs": 0, "cacheScope": "private"});
        let result = if modern { with(result, fresh) } else { result };
        Ok(response(
            StatusCode::OK,
            "application/json",
            reply.with(result),
        ))
    }

    async fn call(
        self: &Arc<Self>,
        name: String,
        arguments: Map<String, Value>,
        stream: bool,
        reply: Reply,
    ) -> Result<Response<Content>, Problem> {
        let tools = self.clone();
        let call = |id| ToProgram::Call {
            id,
            name,
            arguments,
        };
        let mut answer = Box::pin(async move {
            let answer = tools.ask(call).await?;
            let content = answer.get("content").filter(|c| c.is_array());
            let failed = answer.get("isError") == Some(&json!(true));
            Ok(json!({"content": content.unwrap_or(&json!([])), "isError": failed}))
        });
        let ready = match stream {
            true => tokio::time::timeout(SILENT, &mut answer).await.ok(),
            false => Some((&mut answer).await),
        };
        if let Some(ready) = ready {
            return Ok(response(
                StatusCode::OK,
                "application/json",
                reply.with(ready?),
            ));
        }
        let (send, parts) = mpsc::channel(1);
        tokio::spawn(async move {
            loop {
                // The client went away.
                if send
                    .send(Bytes::from_static(b": still working\n\n"))
                    .await
                    .is_err()
                {
                    return;
                }
                let done = tokio::select! {
                    done = tokio::time::timeout(KEEP_ALIVE, &mut answer) => done,
                    _ = send.closed() => return,
                };
                let line = match done {
                    Err(_) => continue,
                    Ok(Ok(result)) => reply.with(result),
                    Ok(Err(p)) => {
                        json!({"jsonrpc": "2.0", "id": reply.id, "error": p.error}).to_string()
                    }
                };
                let last = format!("event: message\ndata: {line}\n\n");
                let _ = send.send(last.into()).await;
                return;
            }
        });
        let mut response = Response::new(Content::Stream(parts));
        let headers = response.headers_mut();
        let kind = HeaderValue::from_static("text/event-stream");
        headers.insert(header::CONTENT_TYPE, kind);
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        Ok(response)
    }
}

/// Whether the request is of the current protocol, whose headers repeat the message.
fn check_version(
    headers: &HeaderMap,
    method: &str,
    params: &Map<String, Value>,
) -> Result<bool, Problem> {
    let bad = |code, text: &str| Problem::new(code, text).status(StatusCode::BAD_REQUEST);
    let sent = |name: &'static str| only(headers, HeaderName::from_static(name));
    let version = sent("mcp-protocol-version");
    let meta = |name: &str| params.get("_meta")?.get(format!("{META}{name}"));
    let asked = match (meta("protocolVersion").and_then(Value::as_str), version) {
        (Some(asked), _) => asked,
        (None, None) => return Ok(false),
        (None, Some(v)) if method == "initialize" || LEGACY.contains(&v) => return Ok(false),
        (None, Some(MODERN)) => return Err(bad(-32602, "_meta has no protocolVersion")),
        (None, Some(other)) => other,
    };
    if version != Some(asked) {
        let text = "MCP-Protocol-Version does not match the message";
        return Err(bad(-32020, text));
    }
    if asked != MODERN {
        let mut unknown = bad(-32022, "Unsupported protocol version");
        let known: Vec<_> = [MODERN].into_iter().chain(LEGACY).collect();
        unknown.error["data"] = json!({"supported": known, "requested": asked});
        return Err(unknown);
    }
    if !meta("clientCapabilities").is_some_and(Value::is_object) {
        return Err(bad(-32602, "_meta has no clientCapabilities"));
    }
    if sent("mcp-method") != Some(method) {
        return Err(bad(-32020, "Mcp-Method does not match the message"));
    }
    // A name in base64 has other letters than the tools may have.
    let name = params.get("name").and_then(Value::as_str);
    if method == "tools/call" && sent("mcp-name") != name {
        return Err(bad(-32020, "Mcp-Name does not match the message"));
    }
    Ok(true)
}

/// A header that may be there only once.
fn only(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    let mut all = headers.get_all(name).iter();
    let first = all.next()?.to_str().ok()?;
    all.next().is_none().then(|| first.trim())
}

/// Takes as long wherever they differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |all, (a, b)| all | (a ^ b)) == 0
}

fn about() -> Value {
    json!({"name": "sennit-pane", "version": env!("CARGO_PKG_VERSION")})
}

fn with(mut a: Value, b: Value) -> Value {
    if let (Some(a), Value::Object(b)) = (a.as_object_mut(), b) {
        a.extend(b);
    }
    a
}

struct Reply {
    id: Value,
    modern: bool,
}

impl Reply {
    fn with(&self, result: Value) -> String {
        let more =
            json!({"resultType": "complete", "_meta": {format!("{META}serverInfo"): about()}});
        let result = if self.modern {
            with(result, more)
        } else {
            result
        };
        json!({"jsonrpc": "2.0", "id": self.id, "result": result}).to_string()
    }
}

/// A JSON-RPC error.
struct Problem {
    error: Value,
    status: StatusCode,
}

impl Problem {
    fn new(code: i32, message: &str) -> Self {
        Self {
            error: json!({"code": code, "message": message}),
            status: StatusCode::OK,
        }
    }

    fn status(self, status: StatusCode) -> Self {
        Self { status, ..self }
    }
}

fn refuse(status: StatusCode, text: &str) -> Response<Content> {
    let mut response = response(status, "text/plain; charset=utf-8", text.into());
    // What it sent is not read.
    let close = HeaderValue::from_static("close");
    response.headers_mut().insert(header::CONNECTION, close);
    response
}

fn response(status: StatusCode, kind: &'static str, text: String) -> Response<Content> {
    let mut response = Response::new(Content::Whole(Full::new(text.into())));
    *response.status_mut() = status;
    if !kind.is_empty() {
        let kind = HeaderValue::from_static(kind);
        response.headers_mut().insert(header::CONTENT_TYPE, kind);
    }
    response
}

enum Content {
    Whole(Full<Bytes>),
    Stream(mpsc::Receiver<Bytes>),
}

impl Body for Content {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        match self.get_mut() {
            Self::Whole(whole) => Pin::new(whole).poll_frame(cx),
            Self::Stream(parts) => parts.poll_recv(cx).map(|p| p.map(|p| Ok(Frame::data(p)))),
        }
    }

    fn is_end_stream(&self) -> bool {
        matches!(self, Self::Whole(whole) if whole.is_end_stream())
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        match self {
            Self::Whole(whole) => whole.size_hint(),
            Self::Stream(_) => Default::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A server whose program adds two numbers, or never answers.
    fn server() -> Arc<Tools> {
        let tools = Tools::start().unwrap();
        let program = Arc::downgrade(&tools);
        tools.connect(Box::new(move |message| {
            let (id, answer) = match message {
                ToProgram::ListTools { id } => (*id, json!({"tools": [{"name": "add"}]})),
                ToProgram::Call { name, .. } if name == "wait" => return true,
                ToProgram::Call {
                    id,
                    name,
                    arguments,
                } if name == "add" => {
                    let sum = arguments["a"].as_i64().unwrap() + 1;
                    let text = json!([{"type": "text", "text": sum.to_string()}]);
                    (*id, json!({"content": text, "isError": false}))
                }
                ToProgram::Call { id, .. } => (*id, json!({"error": "Unknown tool"})),
                _ => return false,
            };
            let program = program.clone();
            tokio::spawn(async move {
                let tools = program.upgrade().unwrap();
                tools.answered(1, id, answer.to_string().as_bytes());
            });
            true
        }));
        tools
    }

    /// Status, headers and content of the answer.
    async fn send(
        tools: &Tools,
        line: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, Value) {
        let mut all = vec![
            ("Host", format!("127.0.0.1:{}", tools.port)),
            ("Authorization", format!("Bearer {}", tools.token)),
            ("Content-Type", "application/json".into()),
            ("Accept", "application/json, text/event-stream".into()),
            ("Content-Length", body.len().to_string()),
            ("Connection", "close".into()),
        ];
        for (name, value) in headers {
            all.retain(|(n, _)| n != name);
            all.push((name, value.to_string()));
        }
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", tools.port))
            .await
            .unwrap();
        let mut text = format!("{line} HTTP/1.1\r\n");
        for (name, value) in all.iter().filter(|(_, v)| !v.is_empty()) {
            text += &format!("{name}: {value}\r\n");
        }
        stream
            .write_all(format!("{text}\r\n{body}").as_bytes())
            .await
            .unwrap();
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer).await;
        let answer = String::from_utf8(answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let body = serde_json::from_str(body).unwrap_or(Value::String(body.into()));
        (status, head.to_lowercase(), body)
    }

    async fn post(tools: &Tools, headers: &[(&str, &str)], body: Value) -> (u16, String, Value) {
        send(tools, "POST /mcp", headers, &body.to_string()).await
    }

    fn rpc(method: &str, params: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
    }

    #[tokio::test]
    async fn only_with_the_token_and_not_for_web_pages() {
        let tools = server();
        let ping = rpc("ping", json!({}));
        assert_eq!(post(&tools, &[], ping.clone()).await.0, 200);
        let right = &tools.token;
        for wrong in [
            "",
            "x",
            "Bearer",
            "Bearer x",
            &right[1..],
            &format!("Bearer {right}2"),
        ] {
            for line in ["POST /mcp", "GET /mcp", "OPTIONS /mcp"] {
                let headers = [("Authorization", wrong)];
                let (status, head, _) = send(&tools, line, &headers, "{}").await;
                assert_eq!(status, 401, "{wrong}");
                assert!(head.contains("www-authenticate: bearer"));
            }
        }
        let port = tools.port;
        for host in [
            "evil.example",
            &format!("evil.example:{port}"),
            "127.0.0.1",
            "127.0.0.1:1",
        ] {
            assert_eq!(
                post(&tools, &[("Host", host)], ping.clone()).await.0,
                403,
                "{host}"
            );
        }
        let https = format!("https://127.0.0.1:{port}");
        for origin in ["https://evil.example", "null", "http://127.0.0.1", &https] {
            let status = post(&tools, &[("Origin", origin)], ping.clone()).await.0;
            assert_eq!(status, 403, "{origin}");
        }
        let own = format!("http://127.0.0.1:{port}");
        assert_eq!(post(&tools, &[("Origin", &own)], ping).await.0, 200);
    }

    #[tokio::test]
    async fn requests_that_are_no_messages() {
        let tools = server();
        let ping = rpc("ping", json!({})).to_string();
        assert_eq!(send(&tools, "GET /mcp", &[], "").await.0, 405);
        assert_eq!(send(&tools, "POST /other", &[], &ping).await.0, 404);
        let text = [("Content-Type", "text/plain")];
        assert_eq!(send(&tools, "POST /mcp", &text, &ping).await.0, 415);
        let large = "x".repeat(MAX_REQUEST + 1);
        assert_eq!(send(&tools, "POST /mcp", &[], &large).await.0, 413);
        let deep = "[".repeat(100_000);
        for (body, code) in [
            ("{", -32700),
            (&deep, -32700),
            ("[]", -32600),
            (r#"{"id":1,"method":"ping"}"#, -32600),
            (r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#, -32600),
            (
                r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[1]}"#,
                -32600,
            ),
        ] {
            let (status, _, answer) = send(&tools, "POST /mcp", &[], body).await;
            assert_eq!(
                (status, &answer["error"]["code"]),
                (400, &json!(code)),
                "{answer}"
            );
        }
    }

    #[tokio::test]
    async fn the_protocol_with_a_handshake() {
        let tools = server();
        for (asked, given) in [("2025-06-18", "2025-06-18"), ("2024-11-05", "2025-11-25")] {
            let hello = rpc("initialize", json!({"protocolVersion": asked}));
            let result = &post(&tools, &[], hello).await.2["result"];
            assert_eq!(result["protocolVersion"], given);
            assert_eq!(result["capabilities"], json!({"tools": {}}));
        }
        let version = [("MCP-Protocol-Version", "2025-11-25")];
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        assert_eq!(post(&tools, &version, note).await.0, 202);
        let list = post(&tools, &version, rpc("tools/list", json!({}))).await.2;
        assert_eq!(list["result"], json!({"tools": [{"name": "add"}]}));
        let call = rpc("tools/call", json!({"name": "add", "arguments": {"a": 2}}));
        let answer = post(&tools, &version, call).await.2;
        let content = json!([{"type": "text", "text": "3"}]);
        assert_eq!(
            answer["result"],
            json!({"content": content, "isError": false})
        );
        for (method, params, code) in [
            ("resources/list", json!({}), -32601),
            ("tools/call", json!({"name": "nothing"}), -32602),
            ("tools/call", json!({"name": 5}), -32602),
            ("tools/call", json!({"name": "add", "arguments": 5}), -32602),
        ] {
            let (status, _, answer) = post(&tools, &version, rpc(method, params)).await;
            assert_eq!((status, &answer["error"]["code"]), (200, &json!(code)));
        }
    }

    #[tokio::test]
    async fn the_protocol_without_one() {
        let tools = server();
        let meta = json!({"io.modelcontextprotocol/protocolVersion": MODERN,
            "io.modelcontextprotocol/clientCapabilities": {}});
        let ask = async |method: &str, headers: &[(&str, &str)], params: Value| {
            let mut all = vec![("MCP-Protocol-Version", MODERN), ("Mcp-Method", method)];
            all.retain(|(n, _)| !headers.iter().any(|(h, _)| h == n));
            all.extend(headers);
            post(&tools, &all, rpc(method, params)).await
        };
        let (status, _, answer) = ask("server/discover", &[], json!({"_meta": meta})).await;
        assert_eq!(
            (status, &answer["result"]["resultType"]),
            (200, &json!("complete"))
        );
        let answer = ask("tools/list", &[], json!({"_meta": meta})).await.2;
        assert_eq!(answer["result"]["cacheScope"], "private");
        let add = json!({"name": "add", "arguments": {"a": 2}, "_meta": meta});
        let named = [("Mcp-Name", "add")];
        let answer = ask("tools/call", &named, add.clone()).await.2;
        assert_eq!(answer["result"]["content"][0]["text"], "3");
        assert_eq!(ask("ping", &[], json!({"_meta": meta})).await.0, 404);
        for wrong in [
            [("Mcp-Name", "other")].as_slice(),
            &[],
            &[named[0], ("Mcp-Method", "tools/list")],
            &[named[0], ("MCP-Protocol-Version", "2025-11-25")],
        ] {
            let (status, _, answer) = ask("tools/call", wrong, add.clone()).await;
            assert_eq!((status, &answer["error"]["code"]), (400, &json!(-32020)));
        }
        let answer = ask("tools/list", &[], json!({"_meta": {}})).await.2;
        assert_eq!(answer["error"]["code"], -32602);
        let old = [("MCP-Protocol-Version", "1900-01-01")];
        let answer = post(&tools, &old, rpc("tools/list", json!({}))).await.2;
        assert_eq!(answer["error"]["data"]["supported"][0], MODERN);
    }

    #[tokio::test]
    async fn a_program_that_ends_leaves_nobody_waiting() {
        let tools = server();
        let wait = rpc("tools/call", json!({"name": "wait"}));
        let end = async {
            while tools.program().waiting.is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // One that ended before does not count.
            tools.disconnect(0);
            assert!(!tools.program().waiting.is_empty());
            tools.disconnect(1);
        };
        let (answer, ()) = tokio::join!(post(&tools, &[], wait.clone()), end);
        assert_eq!(answer.2["error"]["message"], GONE);
        assert_eq!(post(&tools, &[], wait).await.2["error"]["message"], GONE);
    }

    #[tokio::test]
    async fn a_slow_tool_streams() {
        let tools = server();
        let slow = async {
            tokio::time::sleep(SILENT + Duration::from_millis(500)).await;
            tools.answered(1, 1, br#"{"content":[{"type":"text","text":"slept"}]}"#);
        };
        let wait = rpc("tools/call", json!({"name": "wait"}));
        let ((_, head, body), ()) = tokio::join!(post(&tools, &[], wait), slow);
        assert!(head.contains("text/event-stream"));
        let body = body.as_str().unwrap();
        assert!(
            body.contains(": still working") && body.contains("slept"),
            "{body}"
        );
    }
}
