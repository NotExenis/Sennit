//! Talks to the app's own screen control server (the `desktop` crate) the way the CLI would: MCP,
//! one JSON message per line.
use super::lines::{Command, Place, Target};
use crate::mcp::{McpServer, Transport};
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};

/// The first call can wait for the user to answer the system's permission dialog.
const FIRST: Duration = Duration::from_secs(120);
const NEXT: Duration = Duration::from_secs(45);

/// The running server. Dropping it closes its input, on which it lets go of the mouse and ends.
pub struct Driver {
    _child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    asked: u64,
}

/// What `look` gives.
#[derive(Debug, Default, Clone)]
pub struct View {
    /// The windows and the numbered things, for the model.
    pub text: String,
    /// JPEG, base64.
    pub picture: String,
    pub things: Vec<Thing>,
    size: (f64, f64),
    /// Where the screen is on the desktop.
    place: Option<[f64; 4]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Thing {
    pub kind: String,
    pub name: String,
    /// Left, top, width and height on the picture.
    area: Option<[f64; 4]>,
    /// Its middle on the desktop.
    at: Option<(f64, f64)>,
}

fn four(v: &Value) -> Option<[f64; 4]> {
    let n = |i: usize| v[i].as_f64();
    Some([n(0)?, n(1)?, n(2)?, n(3)?])
}

impl View {
    fn read(result: &Value) -> Self {
        let data = &result["structuredContent"];
        let content = result["content"].as_array().into_iter().flatten();
        let mut view = View {
            size: (
                data["size"][0].as_f64().unwrap_or(1.0),
                data["size"][1].as_f64().unwrap_or(1.0),
            ),
            place: four(&data["place"]),
            ..View::default()
        };
        for part in content {
            if let Some(t) = part["text"].as_str() {
                view.text = t.to_string();
            }
            if let Some(d) = part["data"].as_str() {
                view.picture = d.to_string();
            }
        }
        let things = data["things"].as_array().into_iter().flatten();
        view.things = things
            .map(|t| Thing {
                kind: t["kind"].as_str().unwrap_or_default().to_string(),
                name: t["name"].as_str().unwrap_or_default().to_string(),
                area: four(&t["area"]),
                at: t["at"][0].as_f64().zip(t["at"][1].as_f64()),
            })
            .collect();
        view
    }

    /// Finds what the model means: the name decides, the number helps where names are the same.
    pub fn find(&self, target: &Target) -> Result<usize, String> {
        let plain = |t: &str| t.trim().trim_end_matches('…').to_lowercase();
        let name = plain(&target.name);
        let numbered = target
            .number
            .and_then(|n| Some((n, plain(&self.thing(n)?.name))));
        if let Some((n, its)) = &numbered {
            if *its == name {
                return Ok(*n);
            }
            if name.is_empty() {
                return Err(format!("#{n} is \"{its}\": write the name too"));
            }
        }
        if name.is_empty() {
            return Err("there is no such number".into());
        }
        let called = |same: &dyn Fn(&str) -> bool| -> Vec<usize> {
            let names = self.things.iter().map(|t| plain(&t.name));
            let found = names.enumerate().filter(|(_, n)| same(n));
            found.map(|(i, _)| i + 1).collect()
        };
        let mut found = called(&|n| n == name);
        if found.is_empty() && name.chars().count() >= 4 {
            found = called(&|n| n.starts_with(&name));
        }
        match found[..] {
            [one] => Ok(one),
            [] => Err(format!("nothing in the list is called \"{}\"", target.name)),
            _ => Err(format!(
                "several are called \"{}\": give the right number",
                target.name
            )),
        }
    }

    fn thing(&self, number: usize) -> Option<&Thing> {
        self.things.get(number.checked_sub(1)?)
    }

    /// The smallest thing at a point of the picture.
    fn thing_at(&self, x: f64, y: f64) -> Option<&Thing> {
        let on = |a: &[f64; 4]| x >= a[0] && y >= a[1] && x <= a[0] + a[2] && y <= a[1] + a[3];
        let size = |t: &&Thing| t.area.map_or(0.0, |a| a[2] * a[3]);
        self.things
            .iter()
            .filter(|t| t.area.as_ref().is_some_and(on))
            .min_by(|a, b| size(a).total_cmp(&size(b)))
    }

    /// The name of what a command presses, when that is known.
    pub fn pressed(&self, command: &Command) -> Option<&str> {
        let thing = match command {
            Command::Press(target) => self.thing(self.find(target).ok()?),
            Command::Click { x, y, .. } => self.thing_at(*x, *y),
            _ => None,
        };
        thing.map(|t| t.name.as_str())
    }

    /// The place a command is about, in the picture.
    pub fn middle(&self, place: &Place) -> Option<(f64, f64)> {
        match place {
            Place::At(x, y) => Some((*x, *y)),
            Place::Thing(target) => {
                let [x, y, w, h] = self.thing(self.find(target).ok()?)?.area?;
                Some((x + w / 2.0, y + h / 2.0))
            }
        }
    }

    /// Where on the desktop a command works.
    pub fn spot(&self, command: &Command) -> Option<(f64, f64)> {
        let (x, y) = match command {
            Command::Press(target)
            | Command::Fill(target, _)
            | Command::Show(Place::Thing(target), _) => {
                return self.thing(self.find(target).ok()?)?.at
            }
            Command::Click { x, y, .. }
            | Command::Move(x, y)
            | Command::Show(Place::At(x, y), _)
            | Command::Drag([x, y, ..])
            | Command::Scroll(x, y, ..) => (*x, *y),
            _ => return None,
        };
        let [left, top, w, h] = self.place?;
        Some((left + x / self.size.0 * w, top + y / self.size.1 * h))
    }
}

impl Driver {
    pub fn start(server: &McpServer) -> Result<Self, String> {
        let Transport::Stdio { command, args, env } = &server.transport else {
            return Err("screen control is not a program".into());
        };
        let mut cmd = tokio::process::Command::new(command);
        cmd.args(args)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let failed = |e: std::io::Error| format!("screen control did not start: {e}");
        let mut child = crate::exe::quiet(&mut cmd).spawn().map_err(failed)?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err("screen control did not start".into());
        };
        Ok(Self {
            _child: child,
            input,
            output: BufReader::new(output).lines(),
            asked: 0,
        })
    }

    async fn call(&mut self, tool: &str, args: Value) -> Result<Value, String> {
        let gone = || "screen control stopped working".to_string();
        let limit = if self.asked == 0 { FIRST } else { NEXT };
        self.asked += 1;
        let id = self.asked;
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": tool, "arguments": args } });
        self.input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .map_err(|_| gone())?;
        let answer = async {
            loop {
                let line = self.output.next_line().await.ok().flatten()?;
                let v: Value = serde_json::from_str(&line).unwrap_or_default();
                if v["id"] == id {
                    return Some(v);
                }
            }
        };
        let answer = tokio::time::timeout(limit, answer)
            .await
            .map_err(|_| "screen control gave no answer".to_string())?
            .ok_or_else(gone)?;
        let result = &answer["result"];
        if result["isError"] == true || result.is_null() {
            let text = result["content"][0]["text"].as_str();
            return Err(text.unwrap_or("it did not work").to_string());
        }
        Ok(result.clone())
    }

    /// Sees the screen, with what is in the window in front or in `window`.
    pub async fn look(&mut self, window: Option<&str>) -> Result<View, String> {
        let result = self.call("look", json!({ "window": window })).await?;
        Ok(View::read(&result))
    }

    /// Part of the screen, enlarged: JPEG, base64.
    pub async fn zoom(&mut self, [x, y, width, height]: [f64; 4]) -> Result<String, String> {
        let region = json!({ "x": x, "y": y, "width": width, "height": height });
        let result = self.call("screenshot", json!({ "region": region })).await?;
        let picture = result["content"][1]["data"].as_str();
        Ok(picture.unwrap_or_default().to_string())
    }

    /// Does a command that touches the computer, and says what came of it.
    pub async fn act(&mut self, command: &Command, view: &View) -> Result<String, String> {
        let (tool, mut args) = match command {
            Command::Click {
                x,
                y,
                button,
                count,
            } => (
                "click",
                json!({ "x": x, "y": y, "button": button, "count": count }),
            ),
            Command::Move(x, y) => ("move", json!({ "x": x, "y": y })),
            Command::Drag([a, b, c, d]) => (
                "drag",
                json!({ "from_x": a, "from_y": b, "to_x": c, "to_y": d }),
            ),
            Command::Scroll(x, y, right, down) => (
                "scroll",
                json!({ "x": x, "y": y, "right": right, "down": down }),
            ),
            Command::Type(text) => ("type_text", json!({ "text": text })),
            Command::Key(keys) => ("press_key", json!({ "keys": keys })),
            Command::Press(target) => ("press_element", json!({ "number": view.find(target)? })),
            Command::Fill(target, text) => (
                "fill_element",
                json!({ "number": view.find(target)?, "text": text }),
            ),
            Command::Open(name) => ("open", json!({ "name": name })),
            Command::Raise(name) => ("raise_window", json!({ "name": name })),
            Command::Wait(seconds) => ("wait", json!({ "seconds": seconds })),
            _ => return Err("that does not touch the computer".into()),
        };
        args["quick"] = json!(true);
        let result = self.call(tool, args).await?;
        let text = result["content"][0]["text"].as_str();
        Ok(text.unwrap_or_default().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_what_is_where() {
        let view = View::read(&json!({
            "content": [{ "type": "text", "text": "list" }, { "type": "image", "data": "abc" }],
            "structuredContent": { "size": [100, 50], "place": [1000, 0, 200, 100], "things": [
                { "kind": "cell", "name": "Row", "area": [0, 0, 100, 50], "at": [1100, 50] },
                { "kind": "button", "name": "Send", "area": [10, 10, 20, 10], "at": [1040, 30] },
                { "kind": "button", "name": "Hidden", "area": null, "at": null },
            ]},
        }));
        assert_eq!((view.text.as_str(), view.picture.as_str()), ("list", "abc"));
        let click = |x, y| Command::Click {
            x,
            y,
            button: "left",
            count: 1,
        };
        let press = |name: &str, number| {
            Command::Press(Target {
                name: name.into(),
                number,
            })
        };
        assert_eq!(view.pressed(&press("Send", Some(2))), Some("Send"));
        // The name counts, not a wrong number.
        assert_eq!(view.pressed(&press("send", Some(1))), Some("Send"));
        assert_eq!(view.pressed(&press("Send", None)), Some("Send"));
        for wrong in [press("", Some(2)), press("Other", Some(2)), press("", None)] {
            assert_eq!(view.pressed(&wrong), None);
        }
        assert_eq!(view.pressed(&click(15., 15.)), Some("Send"));
        assert_eq!(view.pressed(&click(90., 40.)), Some("Row"));
        assert_eq!(view.spot(&press("Send", Some(2))), Some((1040., 30.)));
        assert_eq!(view.spot(&click(50., 25.)), Some((1100., 50.)));
        let place = |name: &str| {
            Place::Thing(Target {
                name: name.into(),
                number: None,
            })
        };
        assert_eq!(view.middle(&place("Send")), Some((20., 15.)));
        assert_eq!(view.middle(&place("Hidden")), None);
        assert_eq!(view.spot(&press("Hidden", Some(3))), None);
    }

    #[test]
    fn twins_need_their_number() {
        let thing = |name: &str| Thing {
            kind: "button".into(),
            name: name.into(),
            area: None,
            at: None,
        };
        let view = View {
            things: vec![thing("Close"), thing("Close"), thing("Close all windows")],
            ..View::default()
        };
        let find = |name: &str, number| {
            view.find(&Target {
                name: name.into(),
                number,
            })
        };
        assert_eq!(find("Close", Some(2)), Ok(2));
        assert!(find("Close", None).is_err() && find("Close", Some(3)).is_err());
        assert_eq!(find("Close all", None), Ok(3));
        assert!(find("Clo", None).is_err());
    }
}
