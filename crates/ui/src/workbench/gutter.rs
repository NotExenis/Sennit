//! Git change markers in the editor gutter: a small icon and a faint band on lines that
//! are new, changed, or sit just below removed lines (compared with the last commit).
use super::Workbench;
use crate::bridge;
use crate::git::{self, LineMark, MarkKind};
use gpui_kit::component::input::{LineDecoration, LineDecorationProvider};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::SystemTime;

/// The marks of one open file, shared between the tab and its editor's decoration provider.
pub type SharedMarks = Rc<RefCell<Vec<LineMark>>>;

/// What the marks were computed from; when it changes they are computed again.
#[derive(Clone, PartialEq)]
pub struct GutterKey {
    disk: Option<(SystemTime, u64)>,
    git: Option<(char, char)>,
    head: String,
}

pub struct GitMarks(pub SharedMarks);

impl LineDecorationProvider for GitMarks {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let theme = cx.theme();
        self.0
            .borrow()
            .iter()
            .filter(|m| rows.contains(&m.row))
            .map(|m| {
                let (color, icon) = match m.kind {
                    MarkKind::Added => (theme.success, "icons/plus.svg"),
                    MarkKind::Modified => (theme.warning, "icons/pencil.svg"),
                    MarkKind::Deleted => (theme.danger, "icons/minus.svg"),
                };
                let d = LineDecoration::new(m.row).with_gutter_icon(icon, color);
                if m.kind == MarkKind::Deleted {
                    d
                } else {
                    d.with_background(color.opacity(0.1))
                }
            })
            .collect()
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

impl Workbench {
    /// Recomputes the active tab's markers when the file, its git state or HEAD changed.
    /// Cheap when nothing did: it only compares what is already known.
    pub(crate) fn refresh_gutter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.git.as_ref().map(|g| g.root.clone()) else {
            return;
        };
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        if !tab.path.starts_with(&root) || self.remote.is_some() || tab.image.is_some() {
            return;
        }
        let git_state = self.git.as_ref().and_then(|g| {
            let rel = tab
                .path
                .strip_prefix(&root)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            g.changes
                .iter()
                .find(|c| c.rel == rel)
                .map(|c| (c.index, c.worktree))
        });
        let key = GutterKey {
            disk: tab.disk,
            git: git_state,
            head: self
                .git
                .as_ref()
                .map(|g| g.head.clone())
                .unwrap_or_default(),
        };
        if tab.gutter_key.as_ref() == Some(&key) {
            return;
        }
        let untracked = git_state == Some(('?', '?'));
        let (path, marks, editor) = (tab.path.clone(), tab.marks.clone(), tab.editor.clone());
        self.tabs[self.active].gutter_key = Some(key.clone());
        let lines = editor.read(cx).value().lines().count();
        cx.spawn_in(window, async move |this, cx| {
            let p = path.clone();
            let result: Vec<LineMark> = bridge::run(async move {
                tokio::task::spawn_blocking(move || file_marks(&root, &p, untracked, lines))
                    .await
                    .unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            this.update(cx, |this, cx| {
                // The tab may have gone, or changed again meanwhile.
                if this
                    .tabs
                    .iter()
                    .any(|t| t.path == path && t.gutter_key.as_ref() == Some(&key))
                {
                    *marks.borrow_mut() = result;
                    editor.update(cx, |_, cx| cx.notify());
                }
            })
            .ok();
        })
        .detach();
    }
}

fn file_marks(
    root: &std::path::Path,
    path: &std::path::Path,
    untracked: bool,
    lines: usize,
) -> Vec<LineMark> {
    if untracked {
        return (0..lines)
            .map(|row| LineMark {
                row,
                kind: MarkKind::Added,
            })
            .collect();
    }
    git::file_marks(root, path)
}
