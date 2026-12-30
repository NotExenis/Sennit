//! What a pane program and the app say to each other: one JSON object per line, some followed by
//! raw bytes. Unknown messages, widgets and fields are ignored, so newer programs still work.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The version of the protocol, which both sides name in their first message.
pub const PROTOCOL: u32 = 1;

/// How the bytes of a picture are encoded. `Bgra` and `Rgba` are raw, 4 bytes per pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Png,
    Jpeg,
    Bgra,
    Rgba,
}

/// A message from the program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromProgram {
    /// The first message. `tools`: it has tools for the agent.
    Ready {
        protocol: u32,
        #[serde(default)]
        tools: bool,
    },
    /// The answer to `ListTools` or `Call`. It follows as bytes, in JSON.
    Answer {
        id: u64,
    },
    Title {
        title: String,
    },
    /// Shows these widgets instead of what was there.
    View {
        root: Widget,
    },
    /// The picture for the image widgets with this id. Bytes follow.
    Image {
        id: String,
        format: Format,
    },
    /// The program draws the pane itself. `label` is for screen readers.
    Canvas {
        #[serde(default)]
        label: String,
    },
    /// The whole canvas. Bytes follow. Answered with one `Drawn`.
    Frame {
        seq: u64,
        format: Format,
        width: u32,
        height: u32,
    },
    /// Something the user may add to the chat message. `image`: the id of a picture it sent, or
    /// `canvas`.
    Offer {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
    },
    /// Opens a file of the project, at a line counted from 1.
    OpenFile {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<usize>,
    },
    /// Asks the user for a folder that the program may read. Starts it again with the folder in
    /// `Hello`, under this id.
    PickFolder {
        id: String,
    },
    Copy {
        text: String,
    },
    Log {
        text: String,
    },
    /// Its code was changed since it was started.
    Outdated,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextStyle {
    Title,
    #[default]
    Body,
    Muted,
    Code,
    Markdown,
}

/// What the app draws for a program. Ids are unique in a pane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Widget {
    Column {
        children: Vec<Widget>,
    },
    Row {
        children: Vec<Widget>,
    },
    Scroll {
        children: Vec<Widget>,
    },
    Text {
        text: String,
        #[serde(default)]
        style: TextStyle,
    },
    Button {
        id: String,
        label: String,
        #[serde(default)]
        disabled: bool,
    },
    Checkbox {
        id: String,
        label: String,
        #[serde(default)]
        on: bool,
        #[serde(default)]
        disabled: bool,
    },
    /// `value` is where it starts; the user's text stays while the id does.
    Input {
        id: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        placeholder: String,
    },
    Slider {
        id: String,
        min: f64,
        max: f64,
        step: f64,
        value: f64,
    },
    Select {
        id: String,
        options: Vec<String>,
        #[serde(default)]
        value: String,
    },
    Table {
        id: String,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    /// From 0 to 1.
    Progress {
        value: f64,
    },
    /// The picture sent with this id. `hover`: the program wants to know where the mouse is.
    Image {
        id: String,
        #[serde(default)]
        hover: bool,
    },
    Divider,
    #[serde(other)]
    Unknown,
}

/// The look of the app, for programs that draw themselves. Colors are `#rrggbb`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    pub dark: bool,
    pub colors: BTreeMap<String, String>,
    pub font: String,
    pub font_size: f32,
}

/// The keys held down. `cmd` is the Windows key outside macOS.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub cmd: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerKind {
    Down,
    Up,
    Move,
    Leave,
}

/// Who wrote a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedBy {
    User,
    Agent,
}

/// A message to the program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToProgram {
    /// The first message.
    Hello {
        protocol: u32,
        /// Name and version of the app.
        app: String,
        os: String,
        /// The open project, if any.
        folder: Option<String>,
        /// Where the program can keep its own files for this project.
        data_dir: String,
        /// The folders the user picked, by the ids of `PickFolder`.
        #[serde(default)]
        folders: BTreeMap<String, String>,
        theme: Theme,
    },
    /// The agent wants to know its tools. Answered with `{"tools": [...]}`, as in MCP.
    ListTools {
        id: u64,
    },
    /// The agent calls a tool. Answered with `{"content": [...], "isError": false}`, the content
    /// as in MCP, or with `{"error": "..."}` if there is no such tool.
    Call {
        id: u64,
        name: String,
        arguments: serde_json::Map<String, serde_json::Value>,
    },
    Theme(Theme),
    /// The size of the pane in real pixels.
    Size {
        width: u32,
        height: u32,
        scale: f32,
    },
    Shown,
    Hidden,
    /// The answer to every `Frame`. `shown` is false for one that was skipped.
    Drawn {
        seq: u64,
        shown: bool,
    },
    /// Whether the canvas has the keyboard.
    Focus {
        on: bool,
    },
    Pointer {
        kind: PointerKind,
        x: f32,
        y: f32,
        button: Option<String>,
        clicks: usize,
        mods: Mods,
    },
    Wheel {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
        mods: Mods,
    },
    Key {
        key: String,
        down: bool,
        repeat: bool,
        mods: Mods,
    },
    /// Finished text, also what was pasted.
    Text {
        text: String,
    },
    /// A button, or a row of a table.
    Click {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        row: Option<usize>,
    },
    Toggle {
        id: String,
        on: bool,
    },
    /// The value while it changes: text, or the number of a slider.
    Changed {
        id: String,
        value: serde_json::Value,
    },
    /// The value the user settled on.
    Submit {
        id: String,
        value: serde_json::Value,
    },
    /// A click on a picture, in its own pixels.
    Point {
        id: String,
        x: u32,
        y: u32,
    },
    /// The mouse over a picture, or nothing when it left.
    Hover {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<(u32, u32)>,
    },
    Saved {
        path: String,
        by: SavedBy,
    },
    /// The last message was not usable.
    Error {
        text: String,
    },
    /// Finish now.
    Bye,
}

/// Reads one line. The number is how many raw bytes follow it.
pub fn parse(line: &str) -> Result<(FromProgram, usize), serde_json::Error> {
    let count = count(line)?;
    Ok((serde_json::from_str(line)?, count))
}

/// How many raw bytes follow a line. An error means that it is not a JSON object, or does not
/// say so, and then the next message cannot be found.
pub(crate) fn count(line: &str) -> Result<usize, serde_json::Error> {
    #[derive(Deserialize)]
    struct Header {
        #[serde(default)]
        bytes: usize,
    }
    // serde would take a list for the fields in order.
    if !line.trim_start().starts_with('{') {
        return Err(serde::de::Error::custom("not a JSON object"));
    }
    Ok(serde_json::from_str::<Header>(line)?.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn from(v: serde_json::Value) -> FromProgram {
        parse(&v.to_string()).unwrap().0
    }

    #[test]
    fn a_picture_says_how_many_bytes_follow() {
        let (m, bytes) =
            parse(r#"{"type":"image","id":"map","format":"png","bytes":1234}"#).unwrap();
        assert_eq!(bytes, 1234);
        assert_eq!(
            m,
            FromProgram::Image {
                id: "map".into(),
                format: Format::Png
            }
        );
    }

    #[test]
    fn what_a_newer_program_adds_is_ignored() {
        assert_eq!(from(json!({"type":"outdated"})), FromProgram::Outdated);
        assert_eq!(from(json!({"type":"hologram","x":1})), FromProgram::Unknown);
        let m = from(
            json!({"type":"view","root":{"type":"column","gap":3,"children":[
            {"type":"knob","id":"a"}, {"type":"divider"}]}}),
        );
        assert_eq!(
            m,
            FromProgram::View {
                root: Widget::Column {
                    children: vec![Widget::Unknown, Widget::Divider]
                }
            }
        );
    }

    #[test]
    fn missing_or_wrong_fields_are_an_error() {
        for bad in [
            r#"{"type":"view"}"#,
            r#"{"type":"view","root":{"type":"button","id":"a"}}"#,
            r#"{"type":"image","id":"a","format":"gif"}"#,
            r#"{"type":"log","text":"a","bytes":-1}"#,
            r#"{"text":"a"}"#,
            "hello",
            "[5]",
            "5",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn every_widget_can_be_read() {
        let root = json!({"type":"scroll","children":[
            {"type":"row","children":[{"type":"text","text":"Hi","style":"title"},{"type":"text","text":"Hi"}]},
            {"type":"button","id":"b","label":"Run"},
            {"type":"checkbox","id":"c","label":"Fees","on":true},
            {"type":"input","id":"i"},
            {"type":"slider","id":"s","min":0,"max":10,"step":0.5,"value":3},
            {"type":"select","id":"p","options":["ES","NQ"],"value":"NQ"},
            {"type":"table","id":"t","columns":["Trade"],"rows":[["1"]]},
            {"type":"progress","value":0.5},
            {"type":"image","id":"map","hover":true},
            {"type":"divider"}]});
        let FromProgram::View { root } = from(json!({"type":"view","root":root})) else {
            panic!("not a view");
        };
        let again: Widget = serde_json::from_str(&serde_json::to_string(&root).unwrap()).unwrap();
        assert_eq!(root, again);
        assert!(!format!("{root:?}").contains("Unknown"));
    }

    #[test]
    fn messages_to_the_program_look_as_documented() {
        let line = |m: ToProgram| serde_json::to_value(m).unwrap();
        assert_eq!(line(ToProgram::Bye), json!({"type":"bye"}));
        assert_eq!(
            line(ToProgram::Point {
                id: "map".into(),
                x: 412,
                y: 230
            }),
            json!({"type":"point","id":"map","x":412,"y":230})
        );
        assert_eq!(
            line(ToProgram::Saved {
                path: "a.py".into(),
                by: SavedBy::Agent
            }),
            json!({"type":"saved","path":"a.py","by":"agent"})
        );
        assert_eq!(
            line(ToProgram::Theme(Theme::default()))["type"],
            json!("theme")
        );
        assert_eq!(
            line(ToProgram::Hover {
                id: "map".into(),
                at: None
            }),
            json!({"type":"hover","id":"map"})
        );
    }
}
