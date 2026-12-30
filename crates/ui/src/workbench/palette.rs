//! The command palette (Ctrl+Shift+P): every action in one searchable list.
use super::*;
use crate::shape::Corners as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use std::rc::Rc;

/// What picking a row of a list does.
pub(crate) type Act = Rc<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

/// A row of a list the palette shows instead of commands.
#[derive(Clone)]
pub(crate) struct Pick {
    label: String,
    /// More words it is found by.
    keywords: Vec<String>,
    icon: IconName,
    checked: bool,
    act: Act,
}

impl Pick {
    pub(crate) fn new(
        icon: IconName,
        label: impl Into<String>,
        act: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            keywords: Vec::new(),
            icon,
            checked: false,
            act: Rc::new(act),
        }
    }

    pub(crate) fn keywords(mut self, words: impl IntoIterator<Item = String>) -> Self {
        self.keywords.extend(words);
        self
    }

    pub(crate) fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    #[cfg(test)]
    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    fn item(&self) -> CommandItem {
        CommandItem::new()
            .label(self.label.clone())
            .keywords(self.keywords.clone())
            .icon(Icon::new(self.icon))
            .checked(self.checked)
    }
}

/// A list in the palette: what it is, and its rows.
pub(crate) struct Picks {
    title: String,
    rows: Vec<Pick>,
    /// What had the keyboard before, which gets it back.
    back: Option<WeakFocusHandle>,
}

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

    /// Shows a list in the palette. `title` is what the empty search box says.
    pub(crate) fn open_picks(
        &mut self,
        title: impl Into<String>,
        rows: Vec<Pick>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Asked for from the palette or another list: what was there before that.
        let back = match self.palette_picks.take() {
            Some(open) => open.back,
            None => window.focused(cx).map(|h| h.downgrade()),
        };
        self.close_palette(cx);
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.update(cx, |s, cx| s.focus(window, cx));
        self.palette_picks = Some(Picks {
            title: title.into(),
            rows,
            back,
        });
        self.palette = Some(state);
        cx.notify();
    }

    /// Closes a list and gives the keyboard back.
    fn close_picks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let back = self.palette_picks.take().and_then(|p| p.back);
        self.close_palette(cx);
        if let Some(back) = back.and_then(|h| h.upgrade()) {
            window.focus(&back, cx);
        }
    }

    pub(crate) fn close_palette(&mut self, cx: &mut Context<Self>) {
        self.palette_picks = None;
        self.palette_files = None;
        self.palette_locations = None;
        self.palette_symbols = None;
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
            item("Save file as…", &["write", "copy", "rename"], SaveAs),
            item("New untitled file", &["create", "scratch"], NewUntitledFile),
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
            item(
                "Git blame on or off",
                &["who changed", "author", "annotate", "history"],
                ToggleBlame,
            ),
            item("Go to line…", &["jump", "line number"], GoToLine),
            item(
                "Outline of this file…",
                &["go to symbol", "function", "class", "structure"],
                FileOutline,
            ),
            item(
                "Find a name in the project…",
                &["go to symbol", "workspace", "function", "class", "type"],
                FindSymbol,
            ),
            item(
                "Split editor",
                &["side by side", "two files", "same file"],
                SplitEditor,
            ),
            item("Markdown preview", &["md", "render"], ToggleMarkdownPreview),
            item(
                "Format document",
                &["prettier", "rustfmt", "beautify"],
                FormatDocument,
            ),
            item(
                "Quick fix…",
                &["code action", "refactor", "language server"],
                QuickFix,
            ),
            item(
                "Show parameter hints",
                &["signature help", "arguments"],
                ParameterHints,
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
                "Write to the chat, with the selected code",
                &["add selection", "ask", "composer"],
                AddToChat,
            ),
            item(
                "Search in the chat",
                &["find", "message", "conversation"],
                FindInChat,
            ),
            item(
                "Go to your previous message",
                &["chat", "jump", "question"],
                PreviousOwnMessage,
            ),
            item(
                "Go to your next message",
                &["chat", "jump", "question"],
                NextOwnMessage,
            ),
            item(
                "Go to the end of the chat",
                &["newest", "latest", "bottom", "scroll"],
                EndOfChat,
            ),
            item(
                "Bookmarks…",
                &["chat", "marked", "saved messages", "find"],
                ShowBookmarks,
            ),
            item(
                "Fix the problem at the cursor with AI",
                &["error", "warning", "diagnostic"],
                FixWithAi,
            ),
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
            item(
                "Read the chat with the keyboard",
                &["message", "navigate", "copy", "edit", "regenerate"],
                ReadChat,
            ),
            item(
                "Go to a chat…",
                &["switch", "open", "conversation", "find"],
                GoToChat,
            ),
            item(
                "Search all chats",
                &["find", "conversation", "history"],
                SearchChats,
            ),
            item(
                "This chat: pin, tags, archive, rename…",
                &["export", "queue", "waiting message"],
                ChatOptions,
            ),
            item(
                "Answer the agent…",
                &["allow", "deny", "approve", "question", "permission"],
                AnswerAgent,
            ),
            item(
                "Summarize this chat and continue in a fresh session",
                &["context", "compact", "tokens", "full"],
                SummarizeChat,
            ),
            item(
                "Second opinion on the last reply…",
                &["another account", "review", "check", "compare"],
                SecondOpinion,
            ),
            item("Stop the reply", &["cancel", "abort", "agent"], StopReply),
            item(
                "Choose the account for this chat…",
                &["switch", "claude", "codex", "cursor"],
                PickAccount,
            ),
            item(
                "Choose what the agent may do: Ask, Plan, Edit…",
                &["mode", "read only", "permission"],
                PickMode,
            ),
            item("Choose the model…", &["opus", "sonnet", "gpt"], PickModel),
            item("Choose the effort…", &["thinking", "level"], PickEffort),
            item(
                "Files the agent changed…",
                &["open", "revert", "undo", "diff"],
                ChangedFiles,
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
            item(
                "Toggle Zen mode",
                &[
                    "focus",
                    "fullscreen",
                    "full screen",
                    "distraction",
                    "hide panels",
                ],
                ToggleZen,
            ),
            item(
                "Show or hide the program pane",
                &["panes", "window", "tool"],
                TogglePane,
            ),
            item(
                "Show or hide the left bar",
                &["activity bar", "icons", "buttons", "rail", "toggle"],
                ToggleRail,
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
                "Trash on the server",
                &["ssh", "remote", "deleted", "restore", "undelete"],
                ShowRemoteTrash,
            ),
            item(
                "Settings",
                &["preferences", "options", "config", "theme", "colors"],
                ShowSettings,
            ),
            item(
                "Reset all colors and the background",
                &["theme", "appearance", "default look"],
                ResetAppearance,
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
        let picks = self.palette_picks.as_ref();
        let picks_title = picks.map(|p| p.title.clone());
        let commands = match (&files, &locations) {
            _ if picks.is_some() => picks
                .into_iter()
                .flat_map(|p| p.rows.iter().map(Pick::item))
                .collect(),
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
        let close = move |window: &mut Window, cx: &mut App| {
            me.update(cx, |this, cx| this.close_picks(window, cx)).ok();
        };
        let shown = state.entity_id();
        let close_confirm =
            move |ix: gpui_kit::component::IndexPath, window: &mut Window, cx: &mut App| {
                me2.update(cx, |this, cx| {
                    // The command itself may have opened a list.
                    if this.palette.as_ref().map(|p| p.entity_id()) != Some(shown) {
                        return;
                    }
                    if let Some(picks) = &this.palette_picks {
                        let act = picks.rows.get(ix.row).map(|p| p.act.clone());
                        this.close_picks(window, cx);
                        if let Some(act) = act {
                            act(this, window, cx);
                        }
                        return;
                    }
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
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    me3.update(cx, |this, cx| this.close_picks(window, cx)).ok();
                })
                .child(
                    div()
                        .w(px(580.))
                        .max_h(px(420.))
                        .corners_xl()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
                        .child(
                            self.symbol_command(&state, cx)
                                .unwrap_or_else(|| {
                                    Command::new(&state)
                                        .items(commands)
                                        .placeholder(match (&locations, &files) {
                                            _ if picks_title.is_some() => {
                                                picks_title.unwrap_or_default()
                                            }
                                            (Some((title, list)), _) => {
                                                format!("{title} ({}). Type to filter…", list.len())
                                            }
                                            (None, Some(_)) => "Type a file name…".to_string(),
                                            (None, None) => "Type a command…".to_string(),
                                        })
                                        .on_confirm(close_confirm)
                                })
                                .max_h(px(360.))
                                .on_cancel(close),
                        ),
                )
                .into_any_element(),
        )
    }
}
