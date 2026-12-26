//! The command palette (Ctrl+Shift+P): every action in one searchable list.
use super::*;
use gpui_kit::component::command::{Command, CommandItem, CommandState};

fn item(label: &str, keywords: &[&str], action: impl Action) -> CommandItem {
    CommandItem::new()
        .label(label.to_string())
        .keywords(keywords.iter().map(|k| k.to_string()))
        .action(action.boxed_clone())
}

impl Workbench {
    pub(crate) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(cx);
            return;
        }
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |s, cx| s.focus(window, cx));
        self.palette = Some(state);
        cx.notify();
    }

    /// Shows a list of places in the palette; picking one opens the file at that line.
    pub(crate) fn open_location_list(
        &mut self,
        list: Vec<(PathBuf, usize, String)>,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |s, cx| s.focus(window, cx));
        self.palette_files = None;
        self.palette_locations = Some((title.to_string(), list));
        self.palette = Some(state);
        cx.notify();
    }

    pub(crate) fn close_palette(&mut self, cx: &mut Context<Self>) {
        self.palette_files = None;
        self.palette_locations = None;
        if self.palette.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn view_palette(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.palette.clone()?;
        let theme = cx.theme().clone();
        let me = cx.entity().downgrade();
        let me2 = me.clone();
        let commands = vec![
            item("Open folder…", &["workspace", "project"], OpenFolder),
            item(
                "Open folder in new window…",
                &["workspace", "project"],
                OpenFolderInNewWindow,
            ),
            item("Open file…", &["browse"], OpenFile),
            item("New window", &["instance", "project"], NewWindow),
            item("Close folder", &["workspace", "project"], CloseFolder),
            item("Save file", &["write"], Save),
            item("Close tab", &["editor"], CloseTab),
            item(
                "Reopen closed tab",
                &["undo close", "restore"],
                ReopenClosedTab,
            ),
            item("Close other tabs", &["editor", "others"], CloseOtherTabs),
            item("Close saved tabs", &["editor", "clean"], CloseSavedTabs),
            item("Close all tabs", &["editor"], CloseAllTabs),
            item("New file", &["create"], NewFile),
            item("New folder", &["create", "directory"], NewFolder),
            item("Rename selected", &["file", "folder"], RenameEntry),
            item(
                "Delete selected (move to trash)",
                &["remove", "file"],
                DeleteEntry,
            ),
            item("Go to file…", &["open", "quick", "find file"], QuickOpen),
            item(
                "Clone repository…",
                &["git", "download", "github", "checkout"],
                CloneRepository,
            ),
            item("Find in files", &["search", "grep"], FindInFiles),
            item("Go to line…", &["jump", "line number"], GoToLine),
            item("Split editor", &["side by side", "two files"], SplitEditor),
            item("Markdown preview", &["md", "render"], ToggleMarkdownPreview),
            item(
                "Format document",
                &["prettier", "rustfmt", "beautify"],
                FormatDocument,
            ),
            item(
                "Toggle line comment",
                &["comment", "uncomment"],
                ToggleComment,
            ),
            item("Duplicate line down", &["copy line"], DuplicateLineDown),
            item("Duplicate line up", &["copy line"], DuplicateLineUp),
            item("Move line up", &["swap"], MoveLineUp),
            item("Move line down", &["swap"], MoveLineDown),
            item("Delete line", &["remove line"], DeleteLine),
            item(
                "Add next match to selection",
                &["multi cursor", "occurrence"],
                SelectNextMatch,
            ),
            item(
                "Select all matches",
                &["multi cursor", "occurrences"],
                SelectAllMatches,
            ),
            item("New chat", &["conversation"], NewChatAction),
            item(
                "Speak a message",
                &["microphone", "voice", "dictate"],
                ToggleMicrophone,
            ),
            item(
                "Assistant on screen: show or close",
                &["voice", "bubble", "computer use", "skydive", "talk"],
                ToggleAssistant,
            ),
            item("Next chat", &["switch", "tab"], NextChat),
            item("Previous chat", &["switch", "tab"], PreviousChat),
            item("Close chat tab", &["conversation"], CloseChatTab),
            item("Show chat list", &["conversations", "history"], ShowChats),
            item("Show file tree", &["explorer", "files"], ShowFiles),
            item("Toggle chat panel", &["hide", "show"], ToggleChatPane),
            item(
                "Switch between editor and agent view",
                &["agent mode", "ide", "layout", "chats", "changes"],
                ToggleAgentView,
            ),
            item("Toggle agent edits", &["permission", "ai"], ToggleEdits),
            item("Accounts", &["login", "sign in", "claude"], ShowAccounts),
            item(
                "Attempts: one task on several accounts",
                &["compare", "race", "worktree", "parallel", "codex"],
                ShowAttempts,
            ),
            item(
                "Remote hosts (SSH)",
                &["ssh", "server", "connect"],
                ShowHosts,
            ),
            item(
                "Disconnect from server",
                &["ssh", "close", "remote", "local"],
                DisconnectRemote,
            ),
            item(
                "Settings",
                &["preferences", "options", "config"],
                ShowSettings,
            ),
            item("Skills", &["library", "slash", "language"], ShowSkills),
            item(
                "Toggle terminal",
                &["shell", "console", "bash"],
                ToggleTerminal,
            ),
            item("New terminal shell", &["restart", "shell"], NewTerminal),
            item(
                "Zoom in (code)",
                &["font", "bigger", "larger", "size"],
                ZoomIn,
            ),
            item("Zoom out (code)", &["font", "smaller", "size"], ZoomOut),
            item("Reset zoom (code)", &["font", "size", "default"], ZoomReset),
        ];
        let files = self.palette_files.clone();
        let root = self.workspace.clone().unwrap_or_default();
        let locations = self.palette_locations.clone();
        let commands = match (&files, &locations) {
            (_, Some((_, list))) => list
                .iter()
                .map(|(_, _, label)| CommandItem::new().label(label.clone()))
                .collect(),
            (Some(list), _) => list
                .iter()
                .map(|p| {
                    CommandItem::new()
                        .label(p.strip_prefix(&root).unwrap_or(p).display().to_string())
                })
                .collect(),
            (None, None) => commands,
        };
        let close = move |_: &mut Window, cx: &mut App| {
            me.update(cx, |this, cx| this.close_palette(cx)).ok();
        };
        let close_confirm =
            move |ix: gpui_kit::component::IndexPath, window: &mut Window, cx: &mut App| {
                me2.update(cx, |this, cx| {
                    let place = this
                        .palette_locations
                        .as_ref()
                        .and_then(|(_, l)| l.get(ix.row))
                        .map(|(p, line, _)| (p.clone(), *line));
                    let pick = this
                        .palette_files
                        .as_ref()
                        .and_then(|f| f.get(ix.row).cloned());
                    this.close_palette(cx);
                    if let Some((p, line)) = place {
                        this.open_file_at(p, Some(line), window, cx);
                    } else if let Some(p) = pick {
                        this.open_file(p, window, cx);
                    }
                })
                .ok();
            };
        let me3 = cx.entity().downgrade();
        Some(
            div()
                .id("palette-overlay")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(90.))
                .bg(theme.overlay)
                .on_mouse_down(MouseButton::Left, move |_, _w, cx| {
                    me3.update(cx, |this, cx| this.close_palette(cx)).ok();
                })
                .child(
                    div()
                        .w(px(580.))
                        .max_h(px(420.))
                        .rounded_xl()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
                        .child(
                            Command::new(&state)
                                .items(commands)
                                .placeholder(match (&locations, &files) {
                                    (Some((title, list)), _) => {
                                        format!("{title} ({}). Type to filter…", list.len())
                                    }
                                    (None, Some(_)) => "Type a file name…".to_string(),
                                    (None, None) => "Type a command…".to_string(),
                                })
                                .max_h(px(360.))
                                .on_confirm(close_confirm)
                                .on_cancel(close),
                        ),
                )
                .into_any_element(),
        )
    }
}
