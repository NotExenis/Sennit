//! What was open when the app closed (tabs, cursor lines, expanded folders, chat,
//! terminal, window size), stored as JSON in one setting so the next start can bring it
//! back. UI-free so it can be tested.

use serde_json::{json, Value};

/// Settings key holding the JSON.
pub const SETTING: &str = "session";

/// Settings key holding what was open in one project (`None`: without a folder). `SETTING`
/// holds the last one saved by any window; the window size is taken from there.
pub fn project_setting(project: Option<&str>) -> String {
    format!("{SETTING}:{}", project.unwrap_or_default())
}

/// At most this many tabs come back, so a start never builds hundreds of editors.
pub const MAX_TABS: usize = 40;

/// One open editor tab.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SavedTab {
    pub path: String,
    /// 0-based cursor line and column.
    pub line: u32,
    pub col: u32,
    pub preview: bool,
}

/// The window's size (not its position: Wayland does not let apps place windows, and a
/// saved position can be off screen after monitors change).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SavedWindow {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

/// What was written in a chat (`None`: the new one) but not sent: the composer's text and
/// attachments, then the queued messages with theirs.
pub type Unsent = (Option<i64>, String, Vec<String>, Vec<(String, Vec<String>)>);

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Session {
    /// The local folder the tabs belong to.
    pub workspace: Option<String>,
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    pub expanded: Vec<String>,
    /// "files", "search", "git" or "chats".
    pub sidebar: String,
    pub chat: Option<i64>,
    /// Chats open as tabs, in order.
    pub chats: Vec<i64>,
    pub unsent: Vec<Unsent>,
    pub chat_open: bool,
    pub terminal_open: bool,
    pub window: Option<SavedWindow>,
}

impl Session {
    pub fn to_json(&self) -> String {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|t| json!({"path": t.path, "line": t.line, "col": t.col, "preview": t.preview}))
            .collect();
        json!({
            "workspace": self.workspace,
            "tabs": tabs,
            "active": self.active,
            "expanded": self.expanded,
            "sidebar": self.sidebar,
            "chat": self.chat,
            "chats": self.chats,
            "unsent": self.unsent,
            "chat_open": self.chat_open,
            "terminal_open": self.terminal_open,
            "window": self.window.map(|w| json!({
                "width": w.width, "height": w.height, "maximized": w.maximized
            })),
        })
        .to_string()
    }

    /// Reads what `to_json` wrote. Anything missing or malformed is left at its default,
    /// so an old or damaged value never stops the app from starting.
    pub fn from_json(text: &str) -> Self {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return Self::default();
        };
        let str_of = |v: &Value| v.as_str().map(str::to_string);
        let u32_of = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
        let tabs = v["tabs"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|t| {
                        Some(SavedTab {
                            path: str_of(&t["path"]).filter(|p| !p.is_empty())?,
                            line: u32_of(&t["line"]),
                            col: u32_of(&t["col"]),
                            preview: t["preview"].as_bool().unwrap_or(false),
                        })
                    })
                    .take(MAX_TABS)
                    .collect()
            })
            .unwrap_or_default();
        let window = v["window"].as_object().and_then(|w| {
            let width = w.get("width")?.as_f64()? as f32;
            let height = w.get("height")?.as_f64()? as f32;
            (width.is_finite() && height.is_finite() && width > 0. && height > 0.).then(|| {
                SavedWindow {
                    width,
                    height,
                    maximized: w.get("maximized").and_then(Value::as_bool).unwrap_or(false),
                }
            })
        });
        Self {
            workspace: str_of(&v["workspace"]),
            active: v["active"].as_u64().unwrap_or(0) as usize,
            tabs,
            expanded: v["expanded"]
                .as_array()
                .map(|a| a.iter().filter_map(str_of).collect())
                .unwrap_or_default(),
            sidebar: str_of(&v["sidebar"]).unwrap_or_default(),
            chat: v["chat"].as_i64(),
            chats: v["chats"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_i64).take(MAX_TABS).collect())
                .unwrap_or_default(),
            unsent: serde_json::from_value(v["unsent"].clone()).unwrap_or_default(),
            chat_open: v["chat_open"].as_bool().unwrap_or(false),
            terminal_open: v["terminal_open"].as_bool().unwrap_or(false),
            window,
        }
    }

    /// The tabs to reopen in `workspace` (none if they belonged to another folder), and
    /// which of them was active.
    pub fn tabs_for(&self, workspace: &str) -> (&[SavedTab], usize) {
        if self.workspace.as_deref() != Some(workspace) {
            return (&[], 0);
        }
        let active = self.active.min(self.tabs.len().saturating_sub(1));
        (&self.tabs, active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Session {
        Session {
            workspace: Some("/home/u/proj".into()),
            tabs: vec![
                SavedTab {
                    path: "/home/u/proj/a.rs".into(),
                    line: 12,
                    col: 4,
                    preview: false,
                },
                SavedTab {
                    path: "/home/u/proj/b.rs".into(),
                    line: 0,
                    col: 0,
                    preview: true,
                },
            ],
            active: 1,
            expanded: vec!["/home/u/proj".into(), "/home/u/proj/src".into()],
            sidebar: "git".into(),
            chat: Some(7),
            chats: vec![3, 7],
            unsent: vec![
                (None, "draft".into(), vec![], vec![]),
                (
                    Some(7),
                    String::new(),
                    vec!["a.rs".into()],
                    vec![("next".into(), vec![])],
                ),
            ],
            chat_open: true,
            terminal_open: true,
            window: Some(SavedWindow {
                width: 1500.,
                height: 900.,
                maximized: true,
            }),
        }
    }

    #[core::prelude::v1::test]
    fn round_trips() {
        let s = sample();
        assert_eq!(Session::from_json(&s.to_json()), s);
        assert_eq!(
            Session::from_json(&Session::default().to_json()),
            Session::default()
        );
    }

    #[core::prelude::v1::test]
    fn bad_input_falls_back_to_defaults() {
        assert_eq!(Session::from_json(""), Session::default());
        assert_eq!(Session::from_json("not json"), Session::default());
        let s = Session::from_json(
            r#"{"tabs":[{"path":""},{"line":3},{"path":"/x","line":-1}],
                "window":{"width":0,"height":10},"active":"x"}"#,
        );
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.tabs[0].path, "/x");
        assert_eq!(s.tabs[0].line, 0);
        assert_eq!(s.window, None);
        assert_eq!(s.active, 0);
    }

    #[core::prelude::v1::test]
    fn tabs_only_come_back_in_their_own_folder() {
        let s = sample();
        let (tabs, active) = s.tabs_for("/home/u/proj");
        assert_eq!((tabs.len(), active), (2, 1));
        assert!(s.tabs_for("/home/u/other").0.is_empty());
        let mut s = s;
        s.active = 9;
        assert_eq!(s.tabs_for("/home/u/proj").1, 1);
    }

    #[core::prelude::v1::test]
    fn each_project_has_its_own_setting() {
        assert_eq!(project_setting(Some("/a")), "session:/a");
        assert_ne!(project_setting(None), SETTING);
    }

    #[core::prelude::v1::test]
    fn caps_the_number_of_tabs() {
        let s = Session {
            tabs: (0..MAX_TABS + 5)
                .map(|i| SavedTab {
                    path: format!("/f{i}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(Session::from_json(&s.to_json()).tabs.len(), MAX_TABS);
    }
}
