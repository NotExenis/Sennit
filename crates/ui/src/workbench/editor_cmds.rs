//! Editor commands: line editing, comments, multi-cursor selection and Go to line. The text
//! work is in `edit_ops`; this applies it to the focused editor.
use super::edit_ops::{self, Edit, Sel};
use super::Workbench;
use gpui_kit::component::input::{InputEvent, InputState, Position};
use gpui_kit::component::*;
use gpui_kit::*;

actions!(
    editor_cmds,
    [
        ToggleComment,
        DuplicateLineDown,
        DuplicateLineUp,
        MoveLineUp,
        MoveLineDown,
        DeleteLine,
        SelectNextMatch,
        SelectAllMatches,
        GoToLine,
        SplitEditor,
        FormatDocument,
        ToggleMarkdownPreview,
    ]
);

impl Workbench {
    /// Formats tab `i` with its language's formatter as one undo step; with `then_save`,
    /// saves it afterwards (also when no formatter is installed or it fails).
    pub(crate) fn format_tab(
        &mut self,
        i: usize,
        then_save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.tabs.get(i) else {
            return;
        };
        let (path, editor) = (t.path.clone(), t.editor.clone());
        let local = self.remote.is_none();
        let project = self.workspace.clone().filter(|_| local);
        let Some(formatter) = crate::format::find(&path, project.as_deref()) else {
            if then_save {
                self.save_tab(i, false, window, cx);
            } else {
                let names = crate::format::known_names(crate::workspace::language_name(&path));
                self.info_notice = if names.is_empty() {
                    "No formatter is known for this kind of file.".into()
                } else {
                    format!("To format this file, install {}.", names.join(" or "))
                };
                cx.notify();
            }
            return;
        };
        let text = editor.read(cx).value().to_string();
        let cwd = path.parent().map(|p| p.to_path_buf()).filter(|_| local);
        cx.spawn_in(window, async move |this, cx| {
            let input = text.clone();
            let res = crate::bridge::run(crate::format::run(formatter, input, cwd))
                .await
                .and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                let Some(i) = this.tabs.iter().position(|t| t.path == path) else {
                    return;
                };
                match res {
                    Ok(new) => {
                        let editor = this.tabs[i].editor.clone();
                        if editor.read(cx).value().as_ref() != text.as_str() {
                            this.info_notice =
                                "The file changed while it was being formatted, so the result was dropped.".into();
                        } else if new != text {
                            let edit = edit_ops::diff_edit(&text, &new, Vec::new());
                            editor.update(cx, |s, cx| {
                                let pos = s.cursor_position();
                                s.set_selected_range(edit.range.clone(), cx);
                                s.replace(edit.text.clone(), window, cx);
                                s.set_cursor_position(pos, window, cx);
                            });
                        }
                    }
                    Err(e) => this.info_notice = e,
                }
                if then_save {
                    this.save_tab(i, false, window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The tab whose editor has the keyboard focus, else the active tab.
    pub(crate) fn focused_tab(&self, window: &Window, cx: &App) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.editor.focus_handle(cx).contains_focused(window, cx))
            .or_else(|| (self.active < self.tabs.len()).then_some(self.active))
            // Commands never change a file that is not on screen.
            .filter(|_| !self.agent_view.active)
    }

    /// `focused_tab`, unless that is an image tab (which has no text to edit).
    pub(crate) fn focused_text_tab(&self, window: &Window, cx: &App) -> Option<usize> {
        self.focused_tab(window, cx)
            .filter(|&i| self.tabs[i].image.is_none())
    }

    /// Runs `op` on the focused editor's text and selections, then applies the edit as one
    /// undo step.
    fn edit_focused(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: impl FnOnce(&str, &[Sel], &str) -> Option<Edit>,
    ) {
        let Some(i) = self.focused_text_tab(window, cx) else {
            return;
        };
        let lang = super::super::workspace::language_name(&self.tabs[i].path);
        let editor = self.tabs[i].editor.clone();
        let (text, sels) = {
            let s = editor.read(cx);
            (s.value().to_string(), s.selections())
        };
        let Some(edit) = op(&text, &sels, lang) else {
            return;
        };
        editor.update(cx, |s, cx| {
            if !(edit.range.is_empty() && edit.text.is_empty()) {
                s.set_selected_range(edit.range.clone(), cx);
                s.replace(edit.text.clone(), window, cx);
            }
            s.set_selections(edit.sels.clone(), cx);
        });
    }

    /// Replaces the focused editor's selections (no text change).
    fn select_focused(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: impl FnOnce(&str, &[Sel]) -> Option<Vec<Sel>>,
    ) {
        let Some(i) = self.focused_text_tab(window, cx) else {
            return;
        };
        let editor = self.tabs[i].editor.clone();
        let (text, sels) = {
            let s = editor.read(cx);
            (s.value().to_string(), s.selections())
        };
        if let Some(new) = op(&text, &sels) {
            // The newest match goes first so it is the active one (and scrolled to).
            let mut new = new;
            if new.len() > 1 {
                let last = new.remove(new.len() - 1);
                new.insert(0, last);
            }
            editor.update(cx, |s, cx| s.set_selections(new, cx));
        }
    }

    pub(crate) fn open_go_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.get(self.active).is_none_or(|t| t.image.is_some()) {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Line, or line:column"));
        input.update(cx, |s, cx| s.focus(window, cx));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    let text = input.read(cx).value().to_string();
                    this.go_to_line = None;
                    if let Some((line, col)) = edit_ops::parse_line_col(&text) {
                        this.jump_active_to(line, col, window, cx);
                    }
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.go_to_line = None;
                    cx.notify();
                }
                _ => {}
            },
        );
        self.go_to_line = Some((input, sub));
        cx.notify();
    }

    fn jump_active_to(&mut self, line: u32, col: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.get(self.active) else {
            return;
        };
        let editor = t.editor.clone();
        editor.update(cx, |s, cx| {
            s.set_cursor_position(Position::new(line, col), window, cx);
            s.focus(window, cx);
        });
    }

    pub(crate) fn view_go_to_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (input, _) = self.go_to_line.as_ref()?;
        let theme = cx.theme().clone();
        let lines = self
            .tabs
            .get(self.active)
            .map(|t| t.editor.read(cx).value().split('\n').count())
            .unwrap_or(0);
        Some(
            div()
                .absolute()
                .top(px(60.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(360.))
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .shadow_lg()
                        .capture_action(cx.listener(
                            |this, _: &gpui_kit::component::input::Escape, _w, cx| {
                                this.go_to_line = None;
                                cx.notify();
                            },
                        ))
                        .child(gpui_kit::component::input::Input::new(input).small())
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "Go to line 1 to {lines}. Enter to jump, Esc to close."
                                )),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// Adds the editor command handlers to the workbench root.
pub(crate) fn register(root: Stateful<Div>, cx: &mut Context<Workbench>) -> Stateful<Div> {
    root.on_action(cx.listener(|this, _: &ToggleComment, window, cx| {
        this.edit_focused(window, cx, |t, s, lang| {
            edit_ops::toggle_comment(t, s, edit_ops::comment_style(lang)?)
        })
    }))
    .on_action(cx.listener(|this, _: &DuplicateLineDown, window, cx| {
        this.edit_focused(window, cx, |t, s, _| {
            Some(edit_ops::duplicate_lines(t, s, true))
        })
    }))
    .on_action(cx.listener(|this, _: &DuplicateLineUp, window, cx| {
        this.edit_focused(window, cx, |t, s, _| {
            Some(edit_ops::duplicate_lines(t, s, false))
        })
    }))
    .on_action(cx.listener(|this, _: &MoveLineUp, window, cx| {
        this.edit_focused(window, cx, |t, s, _| edit_ops::move_lines(t, s, true))
    }))
    .on_action(cx.listener(|this, _: &MoveLineDown, window, cx| {
        this.edit_focused(window, cx, |t, s, _| edit_ops::move_lines(t, s, false))
    }))
    .on_action(cx.listener(|this, _: &DeleteLine, window, cx| {
        this.edit_focused(window, cx, |t, s, _| Some(edit_ops::delete_lines(t, s)))
    }))
    .on_action(cx.listener(|this, _: &SelectNextMatch, window, cx| {
        this.select_focused(window, cx, edit_ops::select_next)
    }))
    .on_action(cx.listener(|this, _: &SelectAllMatches, window, cx| {
        this.select_focused(window, cx, edit_ops::select_all_matches)
    }))
    .on_action(cx.listener(|this, _: &GoToLine, window, cx| this.open_go_to_line(window, cx)))
    .on_action(cx.listener(|this, _: &SplitEditor, window, cx| this.toggle_split(window, cx)))
    .on_action(cx.listener(|this, _: &FormatDocument, window, cx| {
        if let Some(i) = this.focused_text_tab(window, cx) {
            this.format_tab(i, false, window, cx);
        }
    }))
    .on_action(cx.listener(|this, _: &ToggleMarkdownPreview, window, cx| {
        this.toggle_markdown_preview(window, cx)
    }))
}
