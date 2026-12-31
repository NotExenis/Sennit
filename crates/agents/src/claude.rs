//! Claude Code CLI helpers. Each account is an isolated `CLAUDE_CONFIG_DIR`.
//! We only launch the CLI; credential files are never read.
mod details;
mod subagents;

use crate::backend::{AgentBackend, Run};
use crate::event::{AgentEvent, FileChange, Hunk, RunRequest, Tokens, Usage};
use crate::mode::Mode;
use crate::process::{spawn_cli_on_server, spawn_cli_steerable};
use crate::server::{self, without_mentions, Access, Handler};
use crate::usage::{ModelWeek, UsageReport};
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not run `claude`: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("login did not complete")]
    LoginFailed,
}

/// Environment variables that would make Claude bill an API key, or use another login, instead of
/// the account that was picked.
const OTHER_LOGIN_VARS: [&str; 3] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

/// The CLI running as the account of `dir`, whatever the user's environment says. The only way
/// it may be started.
pub(crate) fn command(dir: &Path) -> Command {
    let mut cmd = Command::new(crate::exe::program("claude"));
    for var in OTHER_LOGIN_VARS {
        cmd.env_remove(var);
    }
    cmd.env("CLAUDE_CONFIG_DIR", dir);
    cmd
}

/// Runs `claude auth login` for the account dir. Opens the browser; resolves
/// when the CLI exits.
pub async fn login(dir: &Path) -> Result<(), Error> {
    std::fs::create_dir_all(dir)?;
    let mut cmd = command(dir);
    cmd.args(["auth", "login"]).kill_on_drop(true);
    let status = crate::exe::detached(&mut cmd).status().await?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::LoginFailed)
    }
}

/// Whether the account dir currently holds a signed-in session.
pub async fn is_logged_in(dir: &Path) -> Result<bool, Error> {
    let mut cmd = command(dir);
    cmd.args(["auth", "status", "--json"])
        .stdin(std::process::Stdio::null());
    let out = crate::exe::quiet(&mut cmd).output().await?;
    Ok(parse_logged_in(&String::from_utf8_lossy(&out.stdout)))
}

fn parse_logged_in(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|v| v["loggedIn"].as_bool())
        .unwrap_or(false)
}

/// "21% used · resets Dec 16, 4:50pm (UTC)" -> the percentage and the reset sentence.
fn parse_limit(rest: &str) -> (Option<f64>, Option<String>) {
    let percent = rest
        .split("% used")
        .next()
        .and_then(|n| n.trim().parse::<f64>().ok())
        .filter(|n| (0.0..=100.0).contains(n));
    let resets = rest
        .split_once("resets ")
        .map(|(_, t)| t.trim().to_string())
        .filter(|t| !t.is_empty());
    (percent, resets)
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// "4:30pm", "5pm", "17:00" -> (hour, minute).
fn parse_clock(s: &str) -> Option<(i8, i8)> {
    let s = s.trim().to_ascii_lowercase();
    let (body, pm) = match (s.strip_suffix("pm"), s.strip_suffix("am")) {
        (Some(b), _) => (b.trim(), Some(true)),
        (_, Some(b)) => (b.trim(), Some(false)),
        _ => (s.as_str(), None),
    };
    let (h, m) = body.split_once(':').unwrap_or((body, "0"));
    let (h, m): (i8, i8) = (h.parse().ok()?, m.parse().ok()?);
    if !(0..60).contains(&m) {
        return None;
    }
    let h = match pm {
        Some(pm) if (1..=12).contains(&h) => h % 12 + if pm { 12 } else { 0 },
        Some(_) => return None,
        None if (0..24).contains(&h) => h,
        None => return None,
    };
    Some((h, m))
}

/// Turns the CLI's reset sentence ("Dec 18, 5pm (Europe/Amsterdam)", "4:30pm (UTC)",
/// "Jan 2, 2027, 9am (…)") into unix seconds. Without a year the next matching date is used.
/// The date and time may also be joined by "at" ("Dec 18 at 5pm"), which is how Apple's date
/// formatting writes it, and any kind of space is accepted.
/// Returns `None` for anything it does not recognise.
pub fn parse_reset_time(text: &str, now: i64) -> Option<i64> {
    let (when, tz) = match text.split_once('(') {
        Some((w, rest)) => (w.trim(), rest.split(')').next().map(str::trim)),
        None => (text.trim(), None),
    };
    let tz = match tz {
        Some(name) => jiff::tz::TimeZone::get(name).ok()?,
        None => jiff::tz::TimeZone::system(),
    };
    let now_zoned = jiff::Timestamp::from_second(now).ok()?.to_zoned(tz.clone());
    let when = when
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(" at ", ", ");
    let parts: Vec<&str> = when
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let (clock, date_parts) = parts.split_last()?;
    let (h, m) = parse_clock(clock)?;
    let at = |date: jiff::civil::Date| -> Option<i64> {
        let dt = date.at(h, m, 0, 0);
        Some(tz.to_zoned(dt).ok()?.timestamp().as_second())
    };
    match date_parts {
        [] => {
            // Only a time: today, or tomorrow when that time has already passed.
            let today = now_zoned.date();
            let t = at(today)?;
            if t >= now - 60 {
                Some(t)
            } else {
                at(today.tomorrow().ok()?)
            }
        }
        [month_day, rest @ ..] => {
            let mut md = month_day.split_whitespace();
            let month = md.next()?.to_ascii_lowercase();
            let month = MONTHS.iter().position(|m| month.starts_with(m))? as i8 + 1;
            let day: i8 = md.next()?.parse().ok()?;
            let year: Option<i16> = match rest {
                [] => None,
                [y] => Some(y.parse().ok()?),
                _ => return None,
            };
            let this_year = now_zoned.year();
            let years = match year {
                Some(y) => vec![y],
                None => vec![this_year, this_year + 1],
            };
            // The reset is never far in the past: take the first candidate from a day ago on.
            years
                .into_iter()
                .filter_map(|y| jiff::civil::Date::new(y, month, day).ok())
                .filter_map(at)
                .find(|t| *t >= now - 86_400)
        }
    }
}

/// Reads the text `claude -p /usage` prints. Unknown lines are ignored.
pub fn parse_usage_text(text: &str) -> UsageReport {
    let mut r = UsageReport::default();
    for line in text.lines() {
        let line = line.trim();
        if line.contains("/limit-reset") {
            r.limit_resets.push(line.to_string());
            continue;
        }
        if let Some(rest) = line.strip_prefix("Current session:") {
            (r.session_percent, r.session_resets) = parse_limit(rest);
        } else if let Some(rest) = line.strip_prefix("Current week (all models):") {
            (r.week_percent, r.week_resets) = parse_limit(rest);
        } else if let Some((name, rest)) = line
            .strip_prefix("Current week (")
            .and_then(|l| l.split_once("):"))
        {
            if let (Some(percent), resets) = parse_limit(rest) {
                r.model_weeks.push(ModelWeek {
                    name: name.to_string(),
                    percent,
                    resets,
                    resets_at: None,
                });
            }
        }
    }
    r
}

/// The command that opens the CLI on its `/limit-reset` screen, where the user picks a
/// limit reset and confirms it (run it with `CLAUDE_CONFIG_DIR` set to the account's folder).
pub fn limit_reset_command() -> Vec<String> {
    vec![
        crate::exe::program("claude").to_string_lossy().into_owned(),
        "/limit-reset".into(),
    ]
}

/// Asks the CLI for the account's current usage (`claude -p /usage`; costs no tokens).
pub async fn fetch_usage(dir: &Path) -> Result<UsageReport, Error> {
    let mut cmd = command(dir);
    cmd.args(["-p", "/usage", "--output-format", "text"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        crate::exe::quiet(&mut cmd).output(),
    )
    .await
    .map_err(|_| Error::Spawn(std::io::Error::other("timed out")))??;
    let mut report = parse_usage_text(&String::from_utf8_lossy(&out.stdout));
    let now = jiff::Timestamp::now().as_second();
    report.session_resets_at = report
        .session_resets
        .as_deref()
        .and_then(|t| parse_reset_time(t, now));
    report.week_resets_at = report
        .week_resets
        .as_deref()
        .and_then(|t| parse_reset_time(t, now));
    for w in &mut report.model_weeks {
        w.resets_at = w.resets.as_deref().and_then(|t| parse_reset_time(t, now));
    }
    if report.session_percent.is_none() && report.week_percent.is_none() {
        return Err(Error::Spawn(std::io::Error::other(
            "the CLI did not report usage (is the account signed in?)",
        )));
    }
    Ok(report)
}

/// One plain question and answer: no tools, no saved session, run outside any project so
/// nothing but `prompt` is sent. Used for small helpers such as writing a commit message.
/// Without a `model` the CLI uses its default.
pub async fn complete(dir: &Path, prompt: String, model: Option<&str>) -> Result<String, Error> {
    use tokio::io::AsyncWriteExt;
    let mut cmd = command(dir);
    cmd.args([
        "-p",
        "--output-format",
        "text",
        "--no-session-persistence",
        "--tools",
        "",
    ])
    .args(model.map(|m| format!("--model={m}")))
    .current_dir(std::env::temp_dir())
    .stdin(std::process::Stdio::piped())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true);
    let mut child = crate::exe::quiet(&mut cmd).spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(prompt.as_bytes()).await?;
    }
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        child.wait_with_output(),
    )
    .await
    .map_err(|_| Error::Spawn(std::io::Error::other("timed out")))??;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() && !text.is_empty() {
        Ok(text)
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(Error::Spawn(std::io::Error::other(if err.is_empty() {
            "the assistant gave no answer".to_string()
        } else {
            err
        })))
    }
}

/// `--model` and `--effort` for the chosen model and effort; values that are not valid ids
/// are left out so the CLI uses its default.
fn model_args(req: &RunRequest) -> Vec<String> {
    let valid = |v: &Option<String>| v.clone().filter(|v| crate::models::is_valid_id(v));
    let mut a = Vec::new();
    if let Some(m) = valid(&req.model) {
        a.push(format!("--model={m}"));
    }
    if let Some(e) = valid(&req.effort) {
        a.push(format!("--effort={e}"));
    }
    a
}

/// The options the chat was started with, without those that would let a turn that only reads do
/// more.
fn own_args(mode: Mode, extra: Vec<&str>) -> Vec<&str> {
    let mut extra = extra;
    let loosens = |a: &str| a.starts_with("--permission-mode=") || a.starts_with("--allowedTools=");
    extra.retain(|a| !(mode.only_reads() && loosens(a)));
    extra
}

/// Runs prompts through `claude -p` with stream-json output.
pub struct ClaudeBackend;

impl AgentBackend for ClaudeBackend {
    fn start(&self, mut req: RunRequest) -> std::io::Result<Run> {
        let place = req.server.take();
        if place.is_some() && !CAN_ASK.load(Ordering::Relaxed) {
            return Err(std::io::Error::other(
                "this version of Claude Code cannot work on a server. Update it (`claude update`), \
                 then try again",
            ));
        }
        // From all rules, before those for the server go.
        let access = place
            .as_ref()
            .map(|p| Arc::new(Access::new(&p.folder, &req)));
        let server_args = place.as_ref().map(|_| server::args(&mut req));
        let mut cmd = command(&req.config_dir);
        cmd.args([
            "-p",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--verbose",
        ]);
        let (appended, extra) = crate::options::split_appended(&req.extra_args);
        let extra = own_args(req.mode, extra);
        let own_mode = extra.iter().any(|a| a.starts_with("--permission-mode="));
        if req.mode.only_reads() || place.is_some() {
            // Said outright: the account's own settings can have another one.
            cmd.args(["--permission-mode", "default"]);
        } else if req.allow_edits && !own_mode {
            cmd.args(["--permission-mode", "acceptEdits"]);
        }
        if let Some(id) = &req.resume {
            cmd.args(["--resume", id]);
        }
        cmd.args(model_args(&req));
        let asks = asks(&req, &extra) || place.is_some();
        let panes = req.panes.as_ref().filter(|_| asks);
        let mut instructions = req.instructions.clone();
        if let Some(offer) = panes {
            instructions = format!("{}\n\n{instructions}", crate::open_pane::guidance(offer));
        }
        if let Some(place) = &place {
            instructions = format!("{}\n\n{instructions}", server::guidance(place));
        }
        // `=` form: text that starts with a dash is still taken as the value.
        cmd.arg(format!(
            "--append-system-prompt={}",
            system_prompt(asks, &instructions, &appended, req.mode)
        ));
        // Each is `--flag` or `--flag=value`, so none can swallow what follows.
        cmd.args(&extra);
        // Removals are always asked about, even when every other command is allowed.
        let mut denied = crate::permissions::removal_rules_except(&req.approved_removals);
        if let Some(args) = server_args {
            cmd.arg("--permission-prompt-tool=stdio").args(args);
            denied = server::denied().collect();
            denied.extend(["EnterPlanMode", "ExitPlanMode"].map(str::to_owned));
            // It would be kept here, in files Claude cannot reach.
            cmd.env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
            cmd.env("MAX_MCP_OUTPUT_TOKENS", "60000");
        } else if asks {
            let rules = serde_json::json!({ "permissions": { "ask": denied } });
            cmd.arg("--permission-prompt-tool=stdio");
            cmd.arg(format!("--settings={rules}"));
            // Come with it, and want more than a yes or no.
            denied = ["EnterPlanMode", "ExitPlanMode"]
                .map(str::to_owned)
                .to_vec();
        }
        if req.mode.only_reads() && place.is_none() {
            denied.extend(crate::permissions::EDIT_TOOLS.map(str::to_owned));
        }
        if !denied.is_empty() {
            cmd.arg("--disallowedTools").args(denied);
        }
        if let Some(path) = &req.mcp_config {
            // `=` form: the flag is variadic and must not swallow what follows.
            let mut arg = std::ffi::OsString::from("--mcp-config=");
            arg.push(path);
            cmd.arg(arg);
        }
        if panes.is_some() {
            cmd.arg(format!("--mcp-config={}", crate::open_pane::config()));
        }
        if !req.mcp_own.is_empty() {
            let own = crate::mcp::claude_config(&req.mcp_own);
            cmd.arg(format!("--mcp-config={own}"));
        }
        let mut allowed: Vec<&str> = req
            .allowed_tools
            .iter()
            .filter(|t| {
                !req.approved_removals.is_empty() || !crate::permissions::is_removal_rule(t)
            })
            .map(String::as_str)
            .collect();
        if panes.is_some() {
            // Only a text.
            allowed.push(crate::open_pane::GUIDE_TOOL);
        }
        if !allowed.is_empty() {
            // Variadic flag: keep it last so nothing else is read as a tool.
            cmd.arg("--allowedTools").args(allowed);
        }
        if let Some(cwd) = &req.cwd {
            cmd.current_dir(cwd);
        }
        // Structured input keeps stdin open for messages sent during the turn (the CLI takes
        // them in at its next step, or starts a turn for them), and is the only way to send
        // images. The CLI echoes each message when it reads it, which is how a sent message
        // is known to have arrived.
        cmd.args(["--input-format=stream-json", "--replay-user-messages"]);
        if FORWARDS_SUBAGENT_TEXT.load(Ordering::Relaxed) {
            cmd.arg("--forward-subagent-text");
        }
        if req.todos {
            cmd.env("CLAUDE_CODE_ENABLE_TODO_TOOLS", "1");
        }
        let offer = panes.cloned().unwrap_or_default();
        let (prompt, images) = (req.prompt, req.images);
        let tracker = subagents::Tracker::new(offer);
        if let (Some(place), Some(access)) = (place, access) {
            return spawn_cli_on_server(
                cmd,
                "claude",
                move || crate::images::claude_message(&without_mentions(&prompt), &images),
                |text| steer_message(&without_mentions(text)),
                access.clone(),
                |answers| Handler::new(place, access, answers).around(tracker.into_parser()),
            );
        }
        spawn_cli_steerable(
            cmd,
            "claude",
            move || crate::images::claude_message(&prompt, &images),
            steer_message,
            tracker.into_parser(),
        )
    }
}

/// The installed CLI has `--forward-subagent-text` (see `probe`). Older ones refuse to start
/// with it; without it only a subagent's tools and final answer are reported.
static FORWARDS_SUBAGENT_TEXT: AtomicBool = AtomicBool::new(false);

/// The installed CLI can ask the app for permission during a turn (see `probe`).
static CAN_ASK: AtomicBool = AtomicBool::new(false);

/// Whether this turn's permission questions go to the user right away. Not in a chat with a
/// `--settings` of its own: the CLI uses only one of them, and ours holds the rules that make it
/// ask before removals.
fn asks(req: &RunRequest, extra: &[impl AsRef<str>]) -> bool {
    let own_settings = extra.iter().any(|a| a.as_ref().starts_with("--settings"));
    req.ask && !own_settings && CAN_ASK.load(Ordering::Relaxed)
}

/// Finds out what the installed CLI can do (`claude --help`), once: later calls return at once,
/// but try again if it did not work. Await it before a turn, or the turn cannot ask.
pub async fn probe() {
    static DONE: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    let _ = DONE.get_or_try_init(look_at_cli).await;
}

async fn look_at_cli() -> Result<(), ()> {
    let mut cmd = Command::new(crate::exe::program("claude"));
    cmd.arg("--help")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let limit = std::time::Duration::from_secs(20);
    match tokio::time::timeout(limit, crate::exe::quiet(&mut cmd).output()).await {
        Ok(Ok(out)) if out.status.success() => {
            let help = String::from_utf8_lossy(&out.stdout);
            let has = |flag: &str| help.contains(flag);
            FORWARDS_SUBAGENT_TEXT.store(has("--forward-subagent-text"), Ordering::Relaxed);
            // `--permission-prompt-tool` itself is not listed, but came before this one.
            CAN_ASK.store(has("--permission-prompts"), Ordering::Relaxed);
            Ok(())
        }
        _ => Err(()),
    }
}

/// A message sent during a turn, as a stream-json stdin line.
fn steer_message(text: &str) -> String {
    crate::images::claude_message(text, &[])
}

/// The text of a user message the CLI echoed back (`--replay-user-messages`). Tool results
/// are user messages too, but are never echoes.
fn replayed_text(v: &Value) -> Option<String> {
    if v["isReplay"] != true {
        return None;
    }
    let content = &v["message"]["content"];
    if let Some(s) = content.as_str() {
        return Some(s.to_owned());
    }
    let blocks = content.as_array()?;
    if blocks.iter().any(|b| b["type"] == "tool_result") {
        return None;
    }
    let texts: Vec<&str> = blocks
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect();
    (!texts.is_empty()).then(|| texts.join("\n"))
}

/// The extra system prompt: how to handle refusals, then the user's standing instructions, then
/// what this chat was started with.
fn system_prompt(asks: bool, instructions: &str, appended: &[&str], mode: Mode) -> String {
    let guidance = if asks {
        crate::permissions::ASKING_GUIDANCE
    } else {
        crate::permissions::DENIAL_GUIDANCE
    };
    std::iter::once(guidance)
        .chain(std::iter::once(instructions))
        .chain(appended.iter().copied())
        .chain(std::iter::once(mode.guidance()))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Parses one stream-json line into zero or more events. Unknown or malformed
/// lines are ignored: the CLI output format is not a stable contract.
pub fn parse_line(line: &str) -> Vec<AgentEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![];
    };
    let str_of = |x: &Value| x.as_str().map(str::to_owned);
    match v["type"].as_str() {
        Some("system") if v["subtype"] == "init" => str_of(&v["session_id"])
            .map(|session_id| AgentEvent::Started { session_id })
            .into_iter()
            .chain(str_of(&v["model"]).map(AgentEvent::Model))
            .collect(),
        // Subagents have events of their own (`subagents::Tracker`).
        Some("stream_event") if v["parent_tool_use_id"].is_string() => vec![],
        Some("stream_event") => {
            let e = &v["event"];
            if e["type"] == "message_delta" {
                return spent(&e["usage"]).into_iter().collect();
            }
            if e["type"] != "content_block_delta" {
                return vec![];
            }
            let delta = &e["delta"];
            let (text, event): (_, fn(String) -> AgentEvent) = match delta["type"].as_str() {
                Some("text_delta") => (&delta["text"], AgentEvent::TextDelta),
                Some("thinking_delta") => (&delta["thinking"], AgentEvent::Thinking),
                _ => return vec![],
            };
            str_of(text)
                .filter(|t| !t.is_empty())
                .map(event)
                .into_iter()
                .collect()
        }
        Some("rate_limit_event") => {
            let info = &v["rate_limit_info"];
            let win = |k: &str| info["unifiedWindows"][k]["utilization"].as_f64();
            let resets = |k: &str| info["unifiedWindows"][k]["resetsAt"].as_i64();
            vec![AgentEvent::Usage(Usage {
                five_hour: win("five_hour"),
                seven_day: win("seven_day"),
                five_hour_resets_at: resets("five_hour"),
                seven_day_resets_at: resets("seven_day"),
                status: str_of(&info["status"]).unwrap_or_default(),
            })]
        }
        Some("assistant") => {
            let tools = v["message"]["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|b| b["type"] == "tool_use")
                .filter_map(|b| {
                    let name = str_of(&b["name"])?;
                    Some(AgentEvent::ToolUse {
                        id: str_of(&b["id"])?,
                        summary: tool_summary(&name, &b["input"]),
                        input: details::input(&name, &b["input"]),
                        name,
                    })
                });
            let renamed = details::renamed_todos(&v).map(AgentEvent::Todo);
            context_size(&v)
                .into_iter()
                .chain(tools)
                .chain(renamed)
                .collect()
        }
        Some("user") if replayed_text(&v).is_some() => replayed_text(&v)
            .map(AgentEvent::InputUsed)
            .into_iter()
            .collect(),
        Some("user") => {
            let change = file_change(&v["tool_use_result"]);
            let mut results: Vec<AgentEvent> = v["message"]["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|b| b["type"] == "tool_result")
                .filter_map(|b| {
                    Some(AgentEvent::ToolResult {
                        id: str_of(&b["tool_use_id"])?,
                        is_error: b["is_error"].as_bool().unwrap_or(false),
                        change: None,
                        output: details::output(&b["content"]),
                    })
                })
                .collect();
            // A result's structured payload belongs to the (single) tool it answers.
            if let (Some(AgentEvent::ToolResult { change: slot, .. }), Some(c)) =
                (results.first_mut(), change)
            {
                *slot = Some(c);
            }
            results.extend(details::todo_change(&v["tool_use_result"]).map(AgentEvent::Todo));
            results
        }
        Some("control_request") => crate::permissions::parse_question(&v)
            .map(AgentEvent::Asks)
            .into_iter()
            .collect(),
        Some("control_response") => crate::open_pane::parse_response(&v).into_iter().collect(),
        Some("control_cancel_request") => str_of(&v["request_id"])
            .map(AgentEvent::AskEnded)
            .into_iter()
            .collect(),
        Some("result") => {
            let mut out = Vec::new();
            let denied = crate::permissions::parse_denials(&v);
            if !denied.is_empty() {
                out.push(AgentEvent::Denied(denied));
            }
            out.extend(context_windows(&v["modelUsage"]));
            out.push(AgentEvent::Done {
                text: str_of(&v["result"]).unwrap_or_default(),
                is_error: v["is_error"].as_bool().unwrap_or(false),
                session_id: str_of(&v["session_id"]),
                cost_usd: v["total_cost_usd"].as_f64(),
            });
            out
        }
        _ => vec![],
    }
}

/// What a step used, from the event that closes it. The totals in a `result` are no help: they go
/// on over all the turns of a session.
fn spent(usage: &Value) -> Option<AgentEvent> {
    let of = |k: &str| usage[k].as_u64().unwrap_or(0);
    let tokens = Tokens {
        fresh: of("input_tokens") + of("cache_creation_input_tokens"),
        cached: of("cache_read_input_tokens"),
        written: of("output_tokens"),
    };
    (tokens != Tokens::default()).then_some(AgentEvent::Spent(tokens))
}

fn context_windows(models: &Value) -> Option<AgentEvent> {
    let models = models.as_object()?.iter();
    let windows: Vec<(String, u64)> = models
        .filter_map(|(id, m)| Some((id.clone(), m["contextWindow"].as_u64()?)))
        .collect();
    (!windows.is_empty()).then_some(AgentEvent::ContextWindows(windows))
}

/// The size of the main conversation after one of its steps. Subagents have a conversation of
/// their own, so their steps say nothing about it.
fn context_size(v: &Value) -> Option<AgentEvent> {
    if v["parent_tool_use_id"].is_string() {
        return None;
    }
    let usage = &v["message"]["usage"];
    let total: u64 = [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ]
    .iter()
    .filter_map(|k| usage[*k].as_u64())
    .sum();
    (total > 0).then_some(AgentEvent::ContextSize(total))
}

/// One short line describing a tool call, for the chat's tool cards.
fn tool_summary(name: &str, input: &Value) -> String {
    let field = |k: &str| input[k].as_str().map(str::to_owned);
    let detail = match name {
        "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => field("file_path"),
        "Bash" => field("command"),
        "Grep" | "Glob" => field("pattern"),
        "WebFetch" => field("url"),
        "WebSearch" => field("query"),
        "Agent" | "Task" => field("description"),
        "TaskCreate" => return format!("To-do {}", field("subject").unwrap_or_default()),
        "TaskUpdate" | "TaskList" | "TaskGet" | "TodoWrite" => return "To-do list".into(),
        crate::permissions::ASK_TOOL => {
            let question = input["questions"][0]["question"].as_str();
            return question.map_or_else(|| "Question".into(), |q| format!("Question: {q}"));
        }
        crate::open_pane::TOOL => {
            let what = if input["restart"] == true {
                "Reload"
            } else {
                "Open"
            };
            return format!("{what} {}", input["name"].as_str().unwrap_or("a pane"));
        }
        crate::open_pane::CREATE_TOOL => {
            let title = input["title"].as_str().unwrap_or("a program");
            return format!("Write {title} for the pane");
        }
        crate::open_pane::GUIDE_TOOL => return "Read how to use the pane".into(),
        _ => None,
    };
    if let Some(action) = name.strip_prefix("mcp__sennit-computer__") {
        return computer_summary(action, input);
    }
    match detail {
        Some(d) => {
            let d: String = d.split_whitespace().collect::<Vec<_>>().join(" ");
            let short: String = d.chars().take(120).collect();
            format!("{name} {short}")
        }
        None => name.to_string(),
    }
}

/// The app's own computer tools, in words.
fn computer_summary(action: &str, input: &Value) -> String {
    let at = match (input["x"].as_f64(), input["y"].as_f64()) {
        (Some(x), Some(y)) => format!(" at {x:.0}, {y:.0}"),
        _ => String::new(),
    };
    let text = |k: &str| {
        let t = input[k].as_str().unwrap_or_default();
        t.chars().take(80).collect::<String>().replace('\n', " ")
    };
    match action {
        "screenshot" => "Computer: look at the screen".into(),
        "type_text" => format!("Computer: type \u{201c}{}\u{201d}", text("text")),
        "press_key" => format!("Computer: press {}", text("keys")),
        other => format!("Computer: {}{at}", other.replace('_', " ")),
    }
}

/// Extracts a file change from a tool result's structured payload (Edit/Write).
fn file_change(r: &Value) -> Option<FileChange> {
    let path = r["filePath"].as_str()?;
    let original = r["originalFile"].as_str().map(str::to_owned);
    let no_patch = r["structuredPatch"].as_array().is_none_or(|a| a.is_empty());
    // Write says `"type": "create"`; without a type, only an explicit null original and no
    // patch (a file written from nothing) counts as created.
    let created = original.is_none()
        && match r["type"].as_str() {
            Some(t) => t == "create",
            None => r["originalFile"].is_null() && no_patch && r["content"].is_string(),
        };
    let mut diff: Vec<String> = r["structuredPatch"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|h| h["lines"].as_array().into_iter().flatten())
        .filter_map(|l| l.as_str().map(str::to_owned))
        .collect();
    if diff.is_empty() && created {
        // A newly created file has no patch: show its content as all additions.
        diff = r["content"]
            .as_str()
            .unwrap_or("")
            .lines()
            .map(|l| format!("+{l}"))
            .collect();
    }
    let mut hunks: Vec<Hunk> = r["structuredPatch"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|h| Hunk {
            lines: h["lines"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l.as_str().map(str::to_owned))
                .collect(),
        })
        .filter(|h| !h.lines.is_empty())
        .collect();
    if hunks.is_empty() && created && !diff.is_empty() {
        hunks.push(Hunk {
            lines: diff.clone(),
        });
    }
    Some(FileChange {
        path: path.into(),
        original,
        created,
        diff,
        hunks,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        model_args, own_args, parse_line, parse_logged_in, parse_usage_text, system_prompt,
        UsageReport,
    };
    use crate::event::{AgentEvent, RunRequest, Tokens};
    use crate::mode::Mode;

    #[test]
    fn computer_tools_are_described_in_words() {
        let of = |tool: &str, input| {
            super::tool_summary(&format!("mcp__sennit-computer__{tool}"), &input)
        };
        let at = serde_json::json!({"x": 10, "y": 20.4});
        assert_eq!(of("click", at), "Computer: click at 10, 20");
        let text = serde_json::json!({"text": "a\nb"});
        assert_eq!(of("type_text", text), "Computer: type \u{201c}a b\u{201d}");
        assert_eq!(
            of("screenshot", serde_json::Value::Null),
            "Computer: look at the screen"
        );
    }

    #[test]
    fn model_and_effort_flags() {
        let req = |model: Option<&str>, effort: Option<&str>| RunRequest {
            config_dir: "/acc".into(),
            prompt: "hi".into(),
            resume: None,
            cwd: None,
            allow_edits: false,
            mode: Default::default(),
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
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
        assert!(model_args(&req(None, None)).is_empty());
        assert_eq!(
            model_args(&req(Some("opus"), Some("xhigh"))),
            ["--model=opus", "--effort=xhigh"]
        );
        assert!(model_args(&req(Some("-p"), Some("a b"))).is_empty());
    }

    #[test]
    fn a_reading_mode_drops_options_that_allow_more() {
        let own = [
            "--permission-mode=acceptEdits",
            "--allowedTools=Bash",
            "--verbose",
        ];
        assert_eq!(own_args(Mode::Edit, own.to_vec()), own);
        assert_eq!(own_args(Mode::Plan, own.to_vec()), ["--verbose"]);
    }

    #[test]
    fn system_prompt_always_explains_refusals() {
        let guidance = crate::permissions::DENIAL_GUIDANCE;
        assert_eq!(system_prompt(false, "  ", &[], Mode::Edit), guidance);
        let all = system_prompt(false, "Use tabs.", &["Be brief."], Mode::Edit);
        assert!(all.ends_with("\n\nUse tabs.\n\nBe brief."));
        let both = system_prompt(false, " Use tabs. ", &[], Mode::Edit);
        assert!(both.starts_with(guidance) && both.ends_with("\n\nUse tabs."));
        assert!(system_prompt(true, "", &[], Mode::Ask).ends_with(Mode::Ask.guidance()));
    }

    #[test]
    fn reads_the_model_and_the_size_of_the_main_conversation() {
        let init =
            r#"{"type":"system","subtype":"init","session_id":"s","model":"claude-haiku-5-5"}"#;
        assert_eq!(
            parse_line(init),
            [
                AgentEvent::Started {
                    session_id: "s".into()
                },
                AgentEvent::Model("claude-haiku-5-5".into())
            ]
        );
        let step = |parent: &str| {
            format!(
                r#"{{"type":"assistant","parent_tool_use_id":{parent},"message":{{"content":[],"usage":{{"input_tokens":2,"cache_creation_input_tokens":3146,"cache_read_input_tokens":649,"output_tokens":4}}}}}}"#
            )
        };
        assert_eq!(parse_line(&step("null")), [AgentEvent::ContextSize(3797)]);
        assert!(parse_line(&step("\"toolu_1\"")).is_empty());
    }

    #[test]
    fn reads_what_a_step_used_and_what_the_models_hold() {
        let step = |parent: &str| {
            format!(
                r#"{{"type":"stream_event","parent_tool_use_id":{parent},"event":{{"type":"message_delta","delta":{{}},"usage":{{"input_tokens":2,"cache_creation_input_tokens":925,"cache_read_input_tokens":30488,"output_tokens":3}}}}}}"#
            )
        };
        let tokens = Tokens {
            fresh: 927,
            cached: 30_488,
            written: 3,
        };
        assert_eq!(parse_line(&step("null")), [AgentEvent::Spent(tokens)]);
        assert!(parse_line(&step("\"toolu_1\"")).is_empty());
        let result = r#"{"type":"result","result":"x","is_error":false,"modelUsage":{"claude-opus-5-6":{"inputTokens":2,"contextWindow":200000},"odd":{}}}"#;
        let windows = vec![("claude-opus-5-6".to_string(), 200_000)];
        assert_eq!(parse_line(result)[0], AgentEvent::ContextWindows(windows));
    }

    #[test]
    fn parses_recorded_fixture() {
        let raw = include_str!("../tests/fixtures/claude_basic.jsonl");
        let events: Vec<_> = raw.lines().flat_map(parse_line).collect();
        assert!(matches!(events.first(), Some(AgentEvent::Started { .. })));
        let text: String = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::TextDelta(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "Hello there, friend!");
        assert!(events
            .iter()
            .any(|e| matches!(e, AgentEvent::Usage(u) if u.five_hour.is_some())));
        match events.last() {
            Some(AgentEvent::Done { text, is_error, .. }) => {
                assert_eq!(text, "Hello there, friend!");
                assert!(!is_error);
            }
            other => panic!("expected Done, got {other:?}"),
        }
    }

    #[test]
    fn parses_tool_events_and_file_changes() {
        let raw = include_str!("../tests/fixtures/claude_tools.jsonl");
        let events: Vec<_> = raw.lines().flat_map(parse_line).collect();
        let uses: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolUse { name, summary, .. } => {
                    Some((name.as_str(), summary.as_str()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(uses.len(), 3);
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::ToolResult { output, .. } if output.starts_with("1\thello world")
        )));
        assert_eq!(uses[0], ("Read", "Read /work/a.txt"));
        let changes: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolResult {
                    change: Some(c), ..
                } => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(changes.len(), 2, "Read has no change; Edit and Write do");
        let edit = changes[0];
        assert_eq!(edit.original.as_deref(), Some("hello world\n"));
        assert!(edit.diff.iter().any(|l| l == "-hello world"));
        assert!(edit.diff.iter().any(|l| l == "+hello rust"));
        assert!(!edit.created);
        let write = changes[1];
        assert_eq!(write.original, None, "created file has no original");
        assert!(write.created);
        assert_eq!(write.diff, vec!["+new".to_string()]);
    }

    #[test]
    fn only_a_reported_creation_counts_as_created() {
        let result = |payload: &str| {
            let line = format!(
                r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t"}}]}},"tool_use_result":{payload}}}"#
            );
            match parse_line(&line).pop() {
                Some(AgentEvent::ToolResult {
                    change: Some(c), ..
                }) => c,
                e => panic!("{e:?}"),
            }
        };
        // An overwrite that does not report the old content must never be undone by deleting.
        let c = result(
            r#"{"type":"update","filePath":"/w/a","content":"x","structuredPatch":[{"lines":["-a","+x"]}]}"#,
        );
        assert!(!c.created && c.original.is_none());
        let c = result(r#"{"filePath":"/w/a","structuredPatch":[{"lines":["-a","+b"]}]}"#);
        assert!(!c.created);
        let c = result(r#"{"type":"create","filePath":"/w/n","content":"hi"}"#);
        assert!(c.created && c.diff == ["+hi"]);
    }

    #[test]
    fn tool_summaries_are_short_single_lines() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"echo a\n   echo b"}}]}}"#;
        match &parse_line(line)[0] {
            AgentEvent::ToolUse { summary, .. } => assert_eq!(summary, "Bash echo a echo b"),
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn echoed_user_messages_are_reported_but_tool_results_are_not() {
        // Shapes recorded from claude 2.1.348 with --replay-user-messages.
        let text = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"Also: end with BANANA."}]},"session_id":"s","parent_tool_use_id":null,"isReplay":true}"#;
        assert_eq!(
            parse_line(text),
            vec![AgentEvent::InputUsed("Also: end with BANANA.".into())]
        );
        let command = r#"{"type":"user","message":{"role":"user","content":"<command-name>/git-commit</command-name>"},"isReplay":true}"#;
        assert_eq!(
            parse_line(command),
            vec![AgentEvent::InputUsed(
                "<command-name>/git-commit</command-name>".into()
            )]
        );
        let tool = r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"t1","type":"tool_result","content":"one","is_error":false}]}}"#;
        assert!(matches!(
            parse_line(tool).as_slice(),
            [AgentEvent::ToolResult { .. }]
        ));
    }

    #[test]
    fn ignores_garbage_and_unknown() {
        assert!(parse_line("not json").is_empty());
        assert!(parse_line(r#"{"type":"something_new","x":1}"#).is_empty());
        assert!(parse_line(r#"{"type":"stream_event","event":{"type":"weird"}}"#).is_empty());
    }

    #[test]
    fn parses_the_usage_command_output() {
        let text = "You are currently using your subscription to power your Claude Code usage\n\nCurrent session: 21% used · resets Dec 16, 4:50pm (Europe/Amsterdam)\nCurrent week (all models): 36% used · resets Dec 18, 9pm (Europe/Amsterdam)\n\nWhat's contributing to your usage?\n  88%  Start fresh\n";
        let r = parse_usage_text(text);
        assert_eq!(r.session_percent, Some(21.0));
        assert_eq!(r.week_percent, Some(36.0));
        assert_eq!(
            r.session_resets.as_deref(),
            Some("Dec 16, 4:50pm (Europe/Amsterdam)")
        );
        assert_eq!(
            r.week_resets.as_deref(),
            Some("Dec 18, 9pm (Europe/Amsterdam)")
        );
        assert_eq!(parse_usage_text("nothing useful"), UsageReport::default());
        assert_eq!(
            parse_usage_text("Current session: 140% used").session_percent,
            None
        );
    }

    #[test]
    fn reads_the_newer_usage_layout_and_limit_resets() {
        // CLI 2.1.348: elapsed time in the window, and lines for the limit resets held.
        let text = "Current session: 66% used · 3h 52m of 5h · resets Dec 21, 11:20pm (Europe/Amsterdam)\nCurrent week (all models): 9% used · day 4 of 7 · resets Dec 25, 5pm (Europe/Amsterdam)\n/limit-reset · 2 resets · first expires Jan 5\n\nLast 24h · 324 requests · 11 sessions\n  65%  Start fresh when you switch tasks · run /clear\n";
        let r = parse_usage_text(text);
        assert_eq!(r.session_percent, Some(66.0));
        assert_eq!(r.week_percent, Some(9.0));
        assert_eq!(
            r.session_resets.as_deref(),
            Some("Dec 21, 11:20pm (Europe/Amsterdam)")
        );
        assert_eq!(
            r.week_resets.as_deref(),
            Some("Dec 25, 5pm (Europe/Amsterdam)")
        );
        assert_eq!(
            r.limit_resets,
            ["/limit-reset · 2 resets · first expires Jan 5"]
        );
    }

    #[test]
    fn reads_weekly_limits_for_some_models() {
        let text = "Current session: 0% used\nCurrent week (all models): 10% used · day 4 of 7 · resets Dec 25, 5pm (UTC)\nCurrent week (Sonnet only): 3% used · resets Dec 26, 9am (UTC)\nCurrent week (Fable): 0% used\nCurrent week (odd): soon\n";
        let r = parse_usage_text(text);
        assert_eq!(r.week_percent, Some(10.0));
        let weeks: Vec<_> = r
            .model_weeks
            .iter()
            .map(|w| (w.name.as_str(), w.percent, w.resets.as_deref()))
            .collect();
        assert_eq!(
            weeks,
            [
                ("Sonnet only", 3.0, Some("Dec 26, 9am (UTC)")),
                ("Fable", 0.0, None)
            ]
        );
    }

    #[test]
    fn reads_reset_sentences() {
        use super::parse_reset_time;
        // 2026-12-17 12:00 UTC.
        let now = 1_797_508_800;
        assert_eq!(
            parse_reset_time("Dec 17, 4:30pm (UTC)", now),
            Some(now + 4 * 3_600 + 1_800)
        );
        assert_eq!(
            parse_reset_time("Dec 18, 5pm (Europe/Amsterdam)", now),
            Some(now + 28 * 3_600)
        );
        assert_eq!(
            parse_reset_time("Dec 18, 9pm (Europe/Amsterdam)", now),
            Some(now + 32 * 3_600)
        );
        // Apple's wording, and the narrow no-break space newer ICU versions put before "PM".
        for text in [
            "Dec 18 at 5pm (Europe/Amsterdam)",
            "Dec 18 at 5:00\u{202f}PM (Europe/Amsterdam)",
            "Dec 18, 2026 at 5pm (Europe/Amsterdam)",
            "Dec 18, 5:00\u{a0}PM (Europe/Amsterdam)",
        ] {
            assert_eq!(
                parse_reset_time(text, now),
                Some(now + 28 * 3_600),
                "{text}"
            );
        }
        // Only a clock time: today if still ahead, else tomorrow.
        assert_eq!(parse_reset_time("1pm (UTC)", now), Some(now + 3_600));
        assert_eq!(parse_reset_time("11am (UTC)", now), Some(now + 23 * 3_600));
        assert_eq!(parse_reset_time("12am (UTC)", now), Some(now + 12 * 3_600));
        // Across the new year.
        assert_eq!(
            parse_reset_time("Jan 2, 9am (UTC)", now),
            Some(1_798_880_400)
        );
        assert_eq!(
            parse_reset_time("Jan 2, 2027, 9am (UTC)", now),
            Some(1_798_880_400)
        );
        assert_eq!(parse_reset_time("soon", now), None);
        assert_eq!(parse_reset_time("Dec 18, 5pm (Not/AZone)", now), None);
        assert_eq!(parse_reset_time("Dec 18, 13pm (UTC)", now), None);
    }

    #[test]
    fn parses_status() {
        assert!(parse_logged_in(r#"{"loggedIn": true}"#));
        assert!(!parse_logged_in(r#"{"loggedIn": false}"#));
        assert!(!parse_logged_in("garbage"));
    }
}
