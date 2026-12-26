//! What the Agent view remembers: whether it is on screen, which of its panes show and how wide
//! they are. One setting (JSON) for the whole app, kept apart from the editor's layout, so each
//! of the two comes back the way it was left. The view is `workbench/agent_view.rs`.

use serde_json::{json, Value};

/// Settings key holding the JSON.
pub const SETTING: &str = "agent_view";

/// Widths a pane can be restored to; anything else is a damaged value.
const WIDTHS: std::ops::RangeInclusive<f32> = 100.0..=4000.0;

#[derive(Debug, Clone, PartialEq)]
pub struct AgentView {
    /// The Agent view is on screen instead of the editor.
    pub active: bool,
    /// The side bar on the left shows, and which one: "chats", "files", "search" or "git".
    pub list: bool,
    pub sidebar: String,
    /// The changed files on the right show.
    pub changes: bool,
    /// The terminal under the chat shows. While the view is on screen `Workbench::show_terminal`
    /// is the one that counts.
    pub terminal: bool,
    pub list_width: f32,
    pub changes_width: f32,
}

impl Default for AgentView {
    fn default() -> Self {
        Self {
            active: false,
            list: true,
            sidebar: "chats".into(),
            changes: true,
            terminal: false,
            list_width: 260.,
            changes_width: 460.,
        }
    }
}

impl AgentView {
    pub fn to_json(&self) -> String {
        json!({
            "active": self.active,
            "list": self.list,
            "sidebar": self.sidebar,
            "changes": self.changes,
            "terminal": self.terminal,
            // Whole pixels, so a rounding difference is not a change to save.
            "list_width": self.list_width.round(),
            "changes_width": self.changes_width.round(),
        })
        .to_string()
    }

    /// Reads what `to_json` wrote; anything missing or malformed stays at its default.
    pub fn from_json(text: &str) -> Self {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        let d = Self::default();
        let flag = |key: &str, default: bool| v[key].as_bool().unwrap_or(default);
        let width = |key: &str, default: f32| {
            let w = v[key].as_f64().map(|w| w as f32);
            w.filter(|w| WIDTHS.contains(w)).unwrap_or(default)
        };
        Self {
            active: flag("active", d.active),
            list: flag("list", d.list),
            sidebar: v["sidebar"].as_str().unwrap_or(&d.sidebar).to_string(),
            changes: flag("changes", d.changes),
            terminal: flag("terminal", d.terminal),
            list_width: width("list_width", d.list_width),
            changes_width: width("changes_width", d.changes_width),
        }
    }

    /// Takes over the widths the user dragged the panes to. `sizes` are those of the panes on
    /// screen from left to right: the side bar (if shown), the chat, the changes (if shown).
    pub fn take_widths(&mut self, sizes: &[f32]) {
        let shown = 1 + usize::from(self.list) + usize::from(self.changes);
        // Not laid out yet, or laid out for other panes.
        if sizes.len() != shown || !sizes.iter().all(|w| WIDTHS.contains(w)) {
            return;
        }
        if self.list {
            self.list_width = sizes[0];
        }
        if self.changes {
            self.changes_width = sizes[shown - 1];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_back_as_it_was_saved() {
        let v = AgentView {
            active: true,
            list: false,
            sidebar: "git".into(),
            changes: false,
            terminal: true,
            list_width: 310.,
            changes_width: 720.,
        };
        assert_eq!(AgentView::from_json(&v.to_json()), v);
    }

    #[test]
    fn missing_or_damaged_values_become_the_defaults() {
        let d = AgentView::default();
        assert!(!d.active, "a new install starts in the editor");
        for text in ["", "nonsense", "[]", "{}", r#"{"list":3,"list_width":-5}"#] {
            assert_eq!(AgentView::from_json(text), d, "{text}");
        }
        let v = AgentView::from_json(r#"{"active":true,"changes_width":1e9}"#);
        assert!(v.active);
        assert_eq!(v.changes_width, d.changes_width);
    }

    #[test]
    fn widths_belong_to_the_panes_on_screen() {
        let mut v = AgentView::default();
        v.take_widths(&[300., 800., 500.]);
        assert_eq!((v.list_width, v.changes_width), (300., 500.));
        v.list = false;
        // Still the sizes of three panes, from before the list was hidden.
        v.take_widths(&[200., 800., 200.]);
        assert_eq!((v.list_width, v.changes_width), (300., 500.));
        v.take_widths(&[900., 640.]);
        assert_eq!((v.list_width, v.changes_width), (300., 640.));
        v.changes = false;
        v.take_widths(&[1500.]);
        assert_eq!((v.list_width, v.changes_width), (300., 640.));
    }
}
