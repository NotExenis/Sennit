//! The root view: all application state, and the top-level layout.
use crate::usage;
use crate::workspace::Entry;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::*;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use store::{Account, Chat, Db, Message as ChatMessage, UsageRecord};
pub use tool_card::ToolCard;

mod accounts;
mod agent_view;
pub(crate) mod assistant;
mod assistant_view;
mod attempt_proof;
mod attempts_view;
mod bars_view;
mod change_preview;
mod chat;
mod chat_extras;
mod chat_find;
pub(crate) use chat_find::{EndOfChat, FindInChat, NextOwnMessage, PreviousOwnMessage};
mod chat_keys;
pub(crate) use chat_keys::{
    AnswerAgent, ChangedFiles, ChatOptions, GoToChat, PickAccount, PickEffort, PickModel, ReadChat,
    SearchChats, StopReply,
};
mod chat_log;
mod chat_marks;
pub(crate) use chat_marks::ShowBookmarks;
mod chat_mode;
pub(crate) use chat_mode::PickMode;
mod chat_rename;
mod context;
pub(crate) use context::SummarizeChat;
mod chat_rows;
mod chat_tabs;
mod chat_view;
mod choices;
mod composer_menu;
pub(crate) mod computer;
pub(crate) use composer_menu::{AddToChat, FixWithAi};
mod context_menu;
mod docking;
mod drafts;
mod edit_card;
mod edit_ops;
mod editor_cmds;
mod pointer;
pub(crate) use editor_cmds::{
    DeleteLine, DuplicateLineDown, DuplicateLineUp, FormatDocument, GoToLine, MoveLineDown,
    MoveLineUp, SelectAllMatches, SelectNextMatch, SplitEditor, ToggleComment,
    ToggleMarkdownPreview,
};
mod looks_view;
mod lsp_glue;
mod market;
mod side_pane;
pub(crate) use lsp_glue::{FindReferences, QuickFix, RenameSymbol, ShowProblems};
mod appearance;
mod rail;
mod signature;
mod suggestions;
pub(crate) use appearance::ResetAppearance;
pub(crate) use blame::ToggleBlame;
pub(crate) use panes::TogglePane;
pub(crate) use rail::ToggleRail;
pub(crate) use save_as::{NewUntitledFile, SaveAs};
pub(crate) use side_pane::SidePane;
pub(crate) use signature::ParameterHints;
pub(crate) use snippet_stops::{Offer, Offers};
pub(crate) use symbols::{FileOutline, FindSymbol};
pub(crate) use zen::ToggleZen;
mod editor_view;
mod ext_page;
mod ext_settings;
mod file_versions;
mod files;
mod focus;
mod found_changes;
mod fs_ops;
mod gutter;
mod halves;
mod hosts;
mod idle;
mod image_tab;
mod kept_changes;
mod keys_view;
mod launch_chat;
mod mcp_view;
mod models;
mod next_idea;
mod notify;
mod palette;
mod panes;
mod pasted;
mod project;
mod proof_view;
mod recover;
mod remote_ai;
mod remote_dialog;
mod remote_trash;
mod reply_acts;
mod reply_copies;
mod restore;
mod reveal;
pub(crate) use restore::saved_window_bounds;
mod blame;
mod save_as;
mod scm;
mod scm_ops;
mod scm_view;
mod search;
mod second_opinion;
mod server_place;
pub(crate) use second_opinion::SecondOpinion;
mod search_preview;
mod settings_view;
mod sidebar_view;
mod skills;
mod snippet_stops;
mod subagents;
mod symbols;
mod tab_drag;
mod terminal_view;
mod toast;
mod tool_card;
mod tool_view;
mod usage_card;
mod usage_page;
mod versions;
mod voice_view;
mod watch;
mod welcome;
mod whats_new;
mod zen;

/// Wraps a scroll box that sits inside a scrolling page so the mouse wheel over it scrolls
/// only the box. gpui hands a wheel event to every scroll container under the mouse; the
/// inner box handles it first (listeners bubble from the innermost element), then this
/// wrapper stops it before it reaches the page.
pub(crate) fn own_scroll(id: impl Into<ElementId>, inner: impl IntoElement) -> Stateful<Div> {
    div()
        .id(id)
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .child(inner)
}

/// Puts an always-visible vertical scroll bar on `area`, a stateful div that scrolls
/// (`overflow_y_scroll`) and is sized by itself or by the returned wrapper. The bar is
/// hidden while the content fits. Its scroll position is kept per `id` across renders.
/// (gpui-component's `overflow_y_scrollbar` fades its bar out when idle, with no per-area
/// switch, hence this.)
pub(crate) fn with_scrollbar(
    id: impl Into<ElementId>,
    area: Stateful<Div>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarMode};
    let id: ElementId = id.into();
    let handle = window
        .use_keyed_state(id.clone(), cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();
    div().relative().child(area.track_scroll(&handle)).child(
        div().absolute().inset_0().child(
            Scrollbar::new(&handle)
                .id((id, "bar"))
                .axis(ScrollbarAxis::Vertical)
                .mode(ScrollbarMode::Always)
                .viewport_from_layout(),
        ),
    )
}

actions!(
    workbench,
    [
        Save,
        OpenFolder,
        OpenFolderInNewWindow,
        OpenFile,
        NewWindow,
        CloseFolder,
        CloseTab,
        ReopenClosedTab,
        CloseOtherTabs,
        CloseSavedTabs,
        CloseAllTabs,
        TogglePalette,
        NewChatAction,
        ToggleMicrophone,
        ToggleAssistant,
        TalkToAssistant,
        NextChat,
        PreviousChat,
        CloseChatTab,
        ToggleChatPane,
        ToggleAgentView,
        ToggleEdits,
        ShowAccounts,
        ShowSkills,
        ShowHosts,
        ShowSettings,
        ShowExtensions,
        ShowAttempts,
        PickExtCommand,
        DisconnectRemote,
        ToggleTerminal,
        NewTerminal,
        PasteInTerminal,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        ShowFiles,
        ShowChats,
        FindInFiles,
        QuickOpen,
        CloneRepository,
        NewFile,
        NewFolder,
        ShowRemoteTrash,
        RenameEntry,
        DeleteEntry,
    ]
);

/// A place in a file for a list: the file, a 0-based line, and the text shown.
pub(crate) type Place = (PathBuf, usize, String);

#[derive(Clone, Copy, PartialEq)]
pub enum Screen {
    Workbench,
    Accounts,
    Skills,
    Hosts,
    Settings,
    Extensions,
    Attempts,
}

#[derive(Clone, Copy, PartialEq)]
pub enum SidebarMode {
    Files,
    Chats,
    Search,
    Git,
}

#[derive(Clone, PartialEq)]
pub enum Status {
    Checking,
    Ready,
    SignedOut,
}

/// A pending file operation in the tree, shown as a small inline prompt.
#[derive(Clone)]
pub enum FsPrompt {
    NewFile {
        dir: PathBuf,
    },
    NewFolder {
        dir: PathBuf,
    },
    Rename {
        path: PathBuf,
    },
    Delete {
        path: PathBuf,
    },
    /// Asked when the server has no trash for this place.
    DeleteForever {
        path: PathBuf,
    },
}

pub struct AccountRow {
    pub account: Account,
    pub status: Status,
    pub usage: Option<UsageRecord>,
}

/// A file the agent changed during the latest turn, merged across its edits.
pub struct ChangeRow {
    pub path: PathBuf,
    /// Content before the first change, when the CLI reported it.
    pub original: Option<String>,
    /// The agent created the file (undoing the change removes it).
    pub created: bool,
    pub diff: Vec<String>,
    /// The separate hunks of the changes, each of which can be undone alone.
    pub hunks: Vec<(agents::Hunk, bool)>,
    /// Whether the user unfolded or folded its diff; `None` leaves it to the panel.
    pub show_diff: Option<bool>,
    pub reverted: bool,
    /// Read back after a restart: the file may have changed since in ways nobody tracked.
    pub restored: bool,
    /// Set if the change, or part of it, was found on the disk and not reported by the CLI.
    pub found: Option<found_changes::FoundRow>,
}

/// Editor options that come from the settings (see `Workbench::configure_editor`).
#[derive(Clone, PartialEq)]
pub struct EditorConfig {
    pub tab_size: usize,
    pub hard_tabs: bool,
    pub wrap: bool,
    pub numbers: bool,
    pub guides: bool,
    pub whitespace: bool,
    pub folding: bool,
    pub close: bool,
    pub smart: bool,
}

/// An open file.
pub struct Tab {
    pub path: PathBuf,
    pub editor: Entity<gpui_kit::component::input::EditorState>,
    /// A second editor while both halves of a split show this file.
    pub(crate) mirror: Option<halves::Mirror>,
    /// Shown in the right half only, and where the half it left was in the text.
    pub(crate) on_right: bool,
    pub(crate) other_half: Option<halves::View>,
    pub dirty: bool,
    /// Number of lines when the file was opened, and the editor options applied to it
    /// (these depend on the size, see `Workbench::editor_config`).
    pub lines: usize,
    pub applied: EditorConfig,
    /// A preview tab (single click in the tree): the next preview replaces it, until it is
    /// edited or opened for real (double click).
    pub preview: bool,
    /// Counts edits, so a delayed auto-save can tell whether the tab changed meanwhile.
    pub edit_gen: u64,
    /// A save of this tab is in flight (a second one must wait for it).
    pub saving: bool,
    /// Ctrl+S was pressed while an automatic save was running: save again when it ends.
    pub save_after: bool,
    /// Remote files: size+mtime when opened or last saved, to detect outside changes.
    pub stamp: Option<remote::FileStamp>,
    /// Local files: size and modified time last seen on disk, to notice outside changes.
    pub disk: Option<(std::time::SystemTime, u64)>,
    /// `disk` has been read at least once (until then `None` means "not looked yet", after
    /// it "the file is missing").
    pub disk_seen: bool,
    /// Git change markers shown in the gutter, and what they were computed from.
    pub marks: gutter::SharedMarks,
    pub gutter_key: Option<gutter::GutterKey>,
    /// The find-bar text last acted on, so the editor jumps to a match only when it changes.
    pub find_query: String,
    /// How the file is stored, so saving writes it back the same way.
    pub encoding: crate::encoding::Encoding,
    /// Its indentation and what to tidy on save, where the project or the text says so.
    pub style: crate::indent::FileStyle,
    /// An image tab: the picture is shown instead of the editor, which stays empty and is
    /// never saved.
    pub image: Option<image_tab::ImageFile>,
    pub _sub: Subscription,
    pub _find: Subscription,
}

/// Refused tool calls waiting for the user's answer.
pub struct PendingApproval {
    pub account: Account,
    pub denials: Vec<agents::Denial>,
    /// The agent carried on with other tools after every refusal, so it probably found
    /// another way: saving a rule then does not re-run the turn.
    pub worked_around: bool,
    /// The user allowed exactly this a moment ago and the CLI refused it again: it protects some
    /// files (`.git`, `.claude`) whatever the rules say.
    pub protected: bool,
}

/// Permission the user gave for the next turn only.
#[derive(Default)]
pub struct Grants {
    pub rules: Vec<String>,
    /// Removal commands the user approved for the next turn.
    pub removals: Vec<String>,
    /// What was refused and is now allowed.
    pub calls: Vec<agents::Denial>,
}

/// What a run was started with and cannot change: a message for other settings needs a new run.
#[derive(Clone, PartialEq)]
pub struct RunSetup {
    pub account: i64,
    pub choice: models::Choice,
    pub allow_edits: bool,
    pub mode: agents::Mode,
    /// What it may do without asking.
    pub rules: Vec<String>,
    /// It may use the mouse and keyboard.
    pub computer: bool,
}

/// A chat's turn while it streams. Dropping it cancels the CLI process.
pub struct ActiveRun {
    pub account: Account,
    pub started: std::time::Instant,
    pub buf: String,
    pub session_id: Option<String>,
    /// Working directory the CLI session ran in (sessions are tied to it).
    pub cwd: PathBuf,
    pub tools: Vec<ToolCard>,
    pub setup: RunSetup,
    /// Calls the CLI refused during this run.
    pub denied: Vec<agents::Denial>,
    /// The refused calls this run was started to do after all.
    pub granted: Vec<agents::Denial>,
    /// How many of `denied` the user was already asked about.
    pub asked: usize,
    /// Calls that wait for the user's answer now, oldest first.
    pub questions: Vec<agents::Question>,
    /// Since when the oldest of them is on top.
    pub question_since: Option<std::time::Instant>,
    /// The answers being given to those with options, by the question's id.
    pub forms: HashMap<String, choices::ChoiceForm>,
    /// Calls (by id) the user said no to, so nobody asks about them again after the reply.
    pub said_no: Vec<String>,
    /// Programs the agent opens in the pane.
    pub panes: panes::by_claude::Openings,
    /// Sends messages into the turn, when the CLI takes them (Claude).
    pub input: Option<agents::RunInput>,
    /// Size of the conversation after the agent's latest step, when the CLI reports it.
    pub context_tokens: Option<u64>,
    /// How many tokens its model can hold, when the CLI says.
    pub window: Option<u64>,
    pub model: Option<String>,
    /// What the reply being written took so far.
    pub spent: context::Spent,
    /// Messages sent into the turn that the agent has not read yet.
    pub steered: Vec<Queued>,
    /// The reply is over and only background subagents or commands keep the run going.
    pub waiting: bool,
    /// Shell commands running in the background, by their descriptions.
    pub commands: Vec<String>,
    /// A reply of this run is stored already.
    pub replied: bool,
    /// The chat of each subagent this run started, by the CLI's id for it.
    pub subagents: HashMap<String, i64>,
    pub _task: Task<()>,
}

impl ActiveRun {
    /// Whether the agent did more than think and write.
    pub fn used_tools(&self) -> bool {
        self.tools.iter().any(|t| !t.is_thought())
    }

    /// Whether the CLI did a first step. It cannot resume a session stopped before that.
    pub fn began(&self) -> bool {
        self.context_tokens.is_some() || !self.buf.trim().is_empty() || self.used_tools()
    }

    /// Calls that were refused, or still waited for an answer, when the run was cut off.
    pub fn never_ran(&self) -> Vec<agents::Denial> {
        let waiting = self.questions.iter().map(|q| q.call.clone());
        self.denied.iter().cloned().chain(waiting).collect()
    }

    /// Refused calls the user has not been asked about, during the reply or after it.
    pub fn not_asked_yet(&self) -> Vec<agents::Denial> {
        let new = self.denied[self.asked..].iter();
        new.filter(|d| !self.said_no.contains(&d.tool_use_id))
            .cloned()
            .collect()
    }
}

/// A message written while a reply was running, waiting to be sent (or read by the agent).
#[derive(Clone, Debug, PartialEq)]
pub struct Queued {
    pub chat_id: i64,
    pub text: String,
    /// Attached files, relative to the agent's folder.
    pub files: Vec<String>,
}

impl Queued {
    /// The message as stored and sent: the text with its attachment note.
    pub fn content(&self) -> String {
        chat::with_attachments(&self.text, &self.files)
    }
}

pub struct Workbench {
    pub(crate) db: Db,
    pub(crate) root: PathBuf,
    pub(crate) screen: Screen,
    pub(crate) sidebar: SidebarMode,
    pub(crate) show_chat: bool,
    pub(crate) layout: Entity<gpui_kit::component::resizable::ResizableState>,
    // accounts
    pub(crate) accounts: Vec<AccountRow>,
    pub(crate) name_input: Entity<InputState>,
    pub(crate) busy_login: Option<String>,
    // chat
    pub(crate) chats: Vec<Chat>,
    pub(crate) current: Option<i64>,
    pub(crate) messages: Vec<ChatMessage>,
    /// Other versions of the chat on screen, and its recorded files.
    versions: versions::ChatVersions,
    /// Chats whose last reply's files are being recorded.
    files_recording: Vec<i64>,
    pub(crate) chat_input: Entity<TextareaState>,
    pub(crate) search_input: Entity<InputState>,
    /// The account of the chat on screen (the others keep theirs, see `chat_account`).
    pub(crate) selected: Option<i64>,
    /// Open chats in tab order (always holds `current`), and the composers of those not shown.
    pub(crate) open_chats: Vec<chat_tabs::ChatTab>,
    pub(crate) parked: HashMap<Option<i64>, chat_tabs::ParkedChat>,
    /// The drafts as they are in the database, of the chats shown since the start.
    drafts_saved: HashMap<Option<i64>, drafts::Draft>,
    fallback: focus::Fallback,
    /// Chats whose reply ended while another one was shown.
    pub(crate) unread: HashSet<i64>,
    /// The replies being written now, by chat.
    pub(crate) runs: HashMap<i64, ActiveRun>,
    /// Subagents at work, by their chat id.
    pub(crate) subs: HashMap<i64, subagents::SubRun>,
    /// The parent of every subagent chat seen in the chat list.
    pub(crate) sub_parents: HashMap<i64, i64>,
    /// Chats whose subagent chats are unfolded in the chat list.
    pub(crate) open_groups: HashSet<i64>,
    /// The chat being renamed in the chat list, if one is.
    pub(crate) renaming: Option<chat_rename::Renaming>,
    /// Commands the agent was refused, by chat; the chat asks the user what to do with them.
    pub(crate) approvals: HashMap<i64, PendingApproval>,
    /// What the user just allowed, applied to that chat's next turn only.
    pub(crate) grants: HashMap<i64, Grants>,
    /// What the user chose for chats left idle, until their next message.
    pub(crate) idle_choices: HashMap<i64, idle::Choice>,
    /// Options chats were started with from a terminal.
    pub(crate) chat_options: launch_chat::PerChat,
    pub(crate) chat_modes: chat_mode::PerChat,
    /// The message box holds a plan: sending it has it carried out.
    pub(crate) planning: bool,
    /// Chats whose reply is to be the summary they go on from.
    pub(crate) summarizing: HashSet<i64>,
    /// What to write next, suggested after the last reply.
    idea: Option<next_idea::Idea>,
    /// The suggestion the message box shows now.
    idea_shown: Option<String>,
    /// Which chat may use the mouse and keyboard.
    pub(crate) computer: computer::Computer,
    /// The assistant that floats on the screen.
    pub(crate) assistant: assistant::Assistant,
    /// The microphone and the voice.
    pub(crate) voice: voice_view::Voice,
    /// Tasks given to several accounts at once (the Attempts page).
    pub(crate) attempts: attempts_view::Attempts,
    /// Title for the new chat, when one was given on the command line.
    pub(crate) new_chat_name: Option<String>,
    pub(crate) notice: String,
    /// The `/usage` card is open above the composer.
    pub(crate) usage_card: bool,
    pub(crate) chat_scroll: ScrollHandle,
    /// The message list view, shown cached (see `chat_log.rs`), and what it last showed.
    pub(crate) chat_log: Entity<chat_log::ChatLog>,
    pub(crate) chat_log_sig: u64,
    pub(crate) reply_copies: reply_copies::ReplyCopies,
    /// The to-do list of each chat's agent, and whether it is folded (in every chat).
    pub(crate) todos: HashMap<i64, Vec<agents::Todo>>,
    pub(crate) todos_folded: bool,
    pub(crate) allow_edits: bool,
    /// File changes from the latest agent turn of each chat.
    pub(crate) changes: HashMap<i64, Vec<ChangeRow>>,
    /// The folders of running replies as they were before, by chat.
    watches: HashMap<i64, found_changes::Watch>,
    slow_folders: found_changes::SlowFolders,
    /// What to know about the list of a chat's changed files, below it.
    pub(crate) change_notes: HashMap<i64, Vec<String>>,
    /// Which parts of those changes the project's check notices (Proof view).
    pub(crate) proofs: proof_view::Proofs,
    // workspace and editor
    pub(crate) workspace: Option<PathBuf>,
    pub(crate) tree: HashMap<PathBuf, Vec<Entry>>,
    pub(crate) expanded: HashSet<PathBuf>,
    /// A background look for changes on disk is running.
    pub(crate) tree_polling: bool,
    /// The file the latest single click in the tree wants to preview. Older requests that
    /// finish reading after a newer one are dropped, so clicking quickly through many files
    /// only creates an editor for the last.
    pub(crate) preview_request: Option<PathBuf>,
    /// When the latest preview click happened (clicks in quick succession are debounced).
    pub(crate) last_preview_at: Option<std::time::Instant>,
    /// The rows the file tree currently shows, and its scroll position.
    pub(crate) tree_flat: Vec<sidebar_view::TreeRow>,
    pub(crate) tree_scroll: UniformListScrollHandle,
    /// How many of the newest messages the chat shows (older ones load on request).
    pub(crate) chat_visible: usize,
    /// Git state of the open local folder (branch, changed files).
    pub(crate) git: Option<crate::git::GitStatus>,
    pub(crate) git_polling: bool,
    pub(crate) scm_input: Entity<TextareaState>,
    pub(crate) scm_busy: bool,
    /// What the Source Control panel lists besides the changes (reloaded while it is open).
    pub(crate) scm_branches: Vec<crate::git::Branch>,
    pub(crate) scm_remotes: Vec<crate::git::Remote>,
    pub(crate) scm_stashes: Vec<crate::git::Stash>,
    pub(crate) scm_tags: Vec<crate::git::Tag>,
    pub(crate) scm_history: Vec<crate::git::Commit>,
    pub(crate) scm_open: scm_ops::ScmOpen,
    /// An inline form (new branch, add remote, ...) and its two text boxes.
    pub(crate) scm_prompt: Option<scm_ops::ScmPrompt>,
    pub(crate) scm_prompt_a: Entity<InputState>,
    pub(crate) scm_prompt_b: Entity<InputState>,
    /// Something destructive waiting for a yes.
    pub(crate) scm_confirm: Option<scm_ops::ScmConfirm>,
    /// The next commit replaces the last one.
    pub(crate) scm_amend: bool,
    /// The Push button found no remote: after one is added, push straight away.
    pub(crate) scm_push_after_add: bool,
    /// A remote to check once the running operation finished (after adding or editing it).
    pub(crate) scm_check_after: Option<String>,
    /// What the last check of each remote found (`None` while checking).
    pub(crate) scm_remote_checks:
        std::collections::HashMap<String, Option<crate::git::RemoteCheck>>,
    /// A clone is running (or waiting for a login in the terminal): where it will land.
    pub(crate) cloning: bool,
    pub(crate) pending_clone: Option<PathBuf>,
    /// The merge message was already put in the message box for this merge.
    pub(crate) scm_merge_prefilled: bool,
    /// A diff to load again once the running operation is done (after staging a hunk).
    pub(crate) scm_reshow: Option<(String, bool, bool)>,
    /// Files attached to the next chat message (relative to the open folder).
    pub(crate) attachments: Vec<String>,
    /// Messages waiting for their chat's running reply to finish, oldest first.
    pub(crate) queued: Vec<Queued>,
    /// A sent message being edited in the composer (sending replaces it and what follows).
    pub(crate) editing: Option<i64>,
    /// The list and memory of the message box.
    pub(crate) composer: composer_menu::Composer,
    /// Claude is drafting a commit message.
    pub(crate) scm_ai_busy: bool,
    pub(crate) scm_diff: Option<scm::ScmDiff>,
    /// A code block of a reply about to be put in a file.
    pub(crate) code_apply: Option<reply_acts::CodeApply>,
    /// The question whether to put files back.
    put_back: Option<file_versions::PutBack>,
    /// How to run the tests of this folder, once looked up.
    pub(crate) test_commands: Option<(PathBuf, Option<String>)>,
    /// Plain (non-error) message shown as a pop-up.
    pub(crate) info_notice: String,
    pub(crate) tick_count: u32,
    /// Quick open: the files offered (the palette shows these instead of commands).
    pub(crate) palette_files: Option<Vec<PathBuf>>,
    /// A list of places (references, problems) shown in the palette: title and
    /// (file, 0-based line, label).
    pub(crate) palette_locations: Option<(String, Vec<Place>)>,
    /// Any other list in the palette.
    pub(crate) palette_picks: Option<palette::Picks>,
    /// The palette lists names (outline or project search) instead of commands.
    pub(crate) palette_symbols: Option<symbols::SymbolList>,
    /// The Go to line box, while open.
    pub(crate) go_to_line: Option<(Entity<InputState>, Subscription)>,
    /// What shows to the right of the editor (split file or Markdown preview).
    pub(crate) side_pane: Option<SidePane>,
    /// Language servers, their problems, and the rename box.
    pub(crate) lsp: lsp_glue::LspState,
    pub(crate) rename_box: Option<lsp_glue::RenameBox>,
    pub(crate) save_as: Option<save_as::SaveBox>,
    pub(crate) blame: blame::BlameState,
    /// Parameter hints at the cursor, while it is inside a call.
    pub(crate) hints: Option<signature::Hints>,
    /// The list of suggestions, while it is open.
    suggestions: Option<suggestions::Suggestions>,
    /// Snippets on offer, and the tab stops of the one just inserted.
    snippets: snippet_stops::SnippetState,
    /// When each pop-up message first showed (for the auto-dismiss).
    pub(crate) toast_since: Vec<(toast::ToastKind, String, std::time::Instant)>,
    /// Side bar width while its edge is being dragged (saved on release).
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active: usize,
    /// A dirty tab whose close was requested once; a second request discards it.
    pub(crate) pending_close: Option<PathBuf>,
    /// Tabs closed by the user, newest last, with their cursor line (Ctrl+Shift+T).
    pub(crate) closed_tabs: Vec<(PathBuf, usize)>,
    pub(crate) editor_notice: String,
    // tree operations
    pub(crate) tree_selected: Option<PathBuf>,
    pub(crate) fs_prompt: Option<FsPrompt>,
    pub(crate) remote_trash: Option<remote_trash::RemoteTrash>,
    /// The explorer's file clipboard: the path and whether it was cut (moved on paste).
    pub(crate) file_clip: Option<(PathBuf, bool)>,
    /// Folder the project search is limited to ("Find in Folder").
    pub(crate) search_scope: Option<PathBuf>,
    /// Folder the next terminal starts in ("Open in Integrated Terminal").
    pub(crate) pending_cwd: Option<PathBuf>,
    pub(crate) fs_input: Entity<InputState>,
    // project search
    pub(crate) search_files_input: Entity<InputState>,
    pub(crate) search_hits: Vec<crate::workspace::SearchHit>,
    pub(crate) search_note: String,
    pub(crate) replace_input: Entity<InputState>,
    /// A replace waiting for the user's confirmation.
    pub(crate) replace_plan: Option<Vec<crate::workspace::ReplacePlan>>,
    /// The search text and replacement the plan was made for.
    pub(crate) replace_key: (String, String),
    /// The last replace that was applied, so it can be undone.
    pub(crate) replace_undo: Option<Vec<crate::workspace::ReplacePlan>>,
    pub(crate) search_running: bool,
    /// Bumped by every search and every edit of the search box; older searches are stale.
    pub(crate) search_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// The text the shown results were found for (the box may have changed since).
    pub(crate) search_query: String,
    /// The switches in the search box, and what the shown results were found with.
    pub(crate) search_opts: crate::matcher::Options,
    pub(crate) search_found: Option<crate::matcher::Matcher>,
    /// Copies of unsaved edits, in case the app crashes.
    pub(crate) recovery: recover::Recovery,
    /// Ctrl+wheel movement not yet turned into a zoom step (touchpads send small amounts).
    pub(crate) zoom_wheel: f32,
    /// Search text to highlight in a file once its tab is open.
    pub(crate) pending_highlight: Option<(PathBuf, String)>,
    /// Line to jump to once a file finishes opening.
    pub(crate) pending_jump: Option<(PathBuf, usize)>,
    // command palette and quitting
    pub(crate) settings: crate::settings::Settings,
    pub(crate) tool_input: Entity<InputState>,
    pub(crate) settings_filter: Entity<InputState>,
    /// The open settings tab: an index into the categories, then Usage, Keyboard and About.
    pub(crate) settings_tab: usize,
    pub(crate) update_status: crate::update::UpdateStatus,
    /// The notes in the "What's new" pop-up; empty while it is closed.
    pub(crate) whats_new: Vec<&'static crate::whats_new::Notes>,
    /// When each account's usage was last read from the account itself (unix seconds).
    pub(crate) usage_asked: HashMap<i64, i64>,
    /// Accounts whose usage is being read right now.
    pub(crate) usage_fetching: std::collections::HashSet<i64>,
    /// Per Claude account, the `/usage` lines about limit resets it holds (from the last read).
    pub(crate) limit_resets: HashMap<i64, Vec<String>>,
    /// Per account, its limits besides the 5-hour and the weekly one (from the last read).
    pub(crate) model_weeks: HashMap<i64, Vec<agents::ModelWeek>>,
    /// When each account's usage was last read successfully (unix seconds).
    pub(crate) usage_read: HashMap<i64, i64>,
    /// Why the last read of an account's usage failed, until one succeeds.
    pub(crate) usage_errors: HashMap<i64, String>,
    /// The minute (unix seconds / 60) usage countdowns were last drawn for.
    pub(crate) usage_minute: i64,
    pub(crate) settings_inputs: HashMap<&'static str, settings_view::SettingInput>,
    pub(crate) settings_notice: String,
    pub(crate) mcp: mcp_view::McpState,
    // keyboard shortcuts
    pub(crate) keymap: crate::keymap::Keymap,
    /// Recently opened local folders, newest first (welcome screen).
    pub(crate) recent: Vec<String>,
    /// The command whose new shortcut is being recorded (the next key press is taken).
    pub(crate) recording: Option<String>,
    pub(crate) keys_notice: String,
    pub(crate) keys_filter: Entity<InputState>,
    pub(crate) _key_capture: Subscription,
    // extensions
    pub(crate) ext_root: PathBuf,
    pub(crate) extensions: Vec<::extensions::Installed>,
    pub(crate) ext: ext_page::ExtState,
    pub(crate) ext_review: Option<ext_page::ExtReview>,
    pub(crate) ext_notice: String,
    pub(crate) ext_git_input: Entity<InputState>,
    pub(crate) ext_busy: bool,
    pub(crate) ext_logs: HashMap<String, Vec<String>>,
    pub(crate) ext_settings: ext_settings::ExtSettings,
    /// The list of language servers on the Extensions page.
    pub(crate) market: market::Market,
    pub(crate) ext_picker: bool,
    pub(crate) ext_picker_filter: Entity<InputState>,
    /// The chosen color theme: `<extension id>::<theme name>`, empty for the default.
    pub(crate) theme_choice: String,
    /// The user's own colors and background picture.
    pub(crate) appearance: appearance::Appearance,
    pub(crate) account_colors: crate::account_colors::AccountColors,
    // remote workspace (None = local)
    pub(crate) remote: Option<std::sync::Arc<remote::Session>>,
    /// A remote file whose save hit a conflict; the next save overwrites.
    pub(crate) overwrite_ok: Option<PathBuf>,
    /// The remote folder mounted (sshfs) for the AI, and whether a mount is in progress.
    pub(crate) mount: Option<remote_ai::RemoteMount>,
    pub(crate) mounting: bool,
    /// The connection the folder dialog browses (a fresh Connect, or the open workspace's).
    pub(crate) rf_session: Option<std::sync::Arc<remote::Session>>,
    /// Host whose login terminal is open, waiting for the connection to come up.
    pub(crate) login_host: Option<String>,
    /// The connection to the open remote folder dropped and needs a login.
    pub(crate) remote_lost: bool,
    /// Servers where the user turned out to be root, as far as looked at.
    pub(crate) root_on: HashSet<String>,
    pub(crate) rf_open: bool,
    pub(crate) rf_dir: String,
    pub(crate) rf_dirs: Vec<String>,
    pub(crate) rf_error: String,
    pub(crate) rf_loading: bool,
    pub(crate) rf_input: Entity<InputState>,
    // ssh hosts
    pub(crate) ssh_config_hosts: Vec<remote::ConfigHost>,
    pub(crate) ssh_manual_hosts: Vec<(i64, String)>,
    pub(crate) ssh_status: std::collections::HashMap<String, hosts::HostStatus>,
    pub(crate) host_input: Entity<InputState>,
    pub(crate) hosts_notice: String,
    // model and effort choice, per provider
    pub(crate) model_prefs: models::Prefs,
    pub(crate) cursor_models: Vec<agents::cursor::Model>,
    /// The provider whose model picker is open.
    pub(crate) model_picker: Option<store::Provider>,
    pub(crate) model_error: String,
    pub(crate) model_filter: Entity<InputState>,
    pub(crate) palette: Option<Entity<gpui_kit::component::command::CommandState>>,
    pub(crate) quit_armed: bool,
    // skills
    pub(crate) library: Vec<::skills::Skill>,
    pub(crate) library_dir: PathBuf,
    /// Git URL each imported skill came from (for updates).
    pub(crate) skill_sources: HashMap<String, String>,
    pub(crate) git_input: Entity<InputState>,
    pub(crate) git_busy: bool,
    /// Skills found in a fetched repository, and the URL they came from.
    pub(crate) git_found: Vec<::skills::Skill>,
    pub(crate) git_found_url: String,
    /// Where the skill under review comes from, and whether it replaces an installed one.
    pub(crate) import_source: Option<String>,
    pub(crate) import_replaces: bool,
    pub(crate) skill_suggestions: Vec<::skills::Suggestion>,
    pub(crate) skills_off: HashMap<i64, HashSet<String>>,
    pub(crate) skill_preview: Option<String>,
    pub(crate) import_candidate: Option<::skills::Skill>,
    pub(crate) skills_notice: String,
    // terminal
    pub(crate) terminal: Option<terminal_view::TerminalPane>,
    /// Terminal tabs other than the active one (they keep running).
    pub(crate) term_tabs: Vec<terminal_view::TerminalPane>,
    /// The tabs shown side by side.
    pub(crate) term_split: crate::term_split::Panes,
    /// While a terminal tab is dragged over the terminal: the pane it would go beside, on
    /// its left (`true`) or right, and the area's bounds.
    pub(crate) term_split_hint: Option<(u64, bool)>,
    pub(crate) term_area: Bounds<Pixels>,
    pub(crate) next_term_id: u64,
    pub(crate) term_search: Option<terminal_view::TermSearch>,
    pub(crate) term_search_input: Entity<InputState>,
    pub(crate) rf_selected: Option<String>,
    pub(crate) show_terminal: bool,
    pub(crate) term_layout: Entity<gpui_kit::component::resizable::ResizableState>,
    // movable panels
    /// The welcome screen hides the chat until the user opens it there.
    pub(crate) welcome_chat: bool,
    /// The panel being dragged to a new place (drop zones are shown).
    pub(crate) panel_drag: Option<crate::layout::Panel>,
    /// Split sizes inside the left, right and bottom docks.
    pub(crate) dock_states: [Entity<gpui_kit::component::resizable::ResizableState>; 3],
    /// Which panels the size states were made for; a change starts them fresh.
    pub(crate) layout_sig: String,
    /// Panel order (`layout::ORDER_SETTING`), kept here so rendering never reads the DB.
    pub(crate) panel_order: String,
    /// The side bar was opened by the user (it is shown without a folder too).
    pub(crate) sidebar_wanted: bool,
    /// The side bar was closed with its bar's close button.
    pub(crate) sidebar_closed: bool,
    pub(crate) zen: Option<zen::Zen>,
    pub(crate) panes: panes::Panes,
    pub(crate) bars: bars_view::Bars,
    pub(crate) looks: looks_view::Looks,
    pub(crate) project_look: looks_view::ProjectLook,
    /// Panels on screen and their areas (window pixels), for the drop hit test.
    pub(crate) shown_panels: Vec<crate::layout::Panel>,
    pub(crate) panel_rects: Vec<(crate::layout::Panel, Bounds<Pixels>)>,
    /// The docking area, and where the dragged panel would land if dropped now.
    pub(crate) dock_area: Bounds<Pixels>,
    pub(crate) drop_target: Option<crate::layout::DropTarget>,
    /// Tabs being dragged to a new place (shown faded), and the terminal tab order the
    /// user chose by dragging.
    pub(crate) dragging_tab: Option<usize>,
    pub(crate) dragging_term: Option<u64>,
    pub(crate) term_order: Vec<u64>,
    /// The last session JSON written (`restore.rs`), so unchanged state is not rewritten.
    /// With the setting it was written to.
    pub(crate) session_saved: (String, String),
    /// True while the previous session's tabs are being reopened: nothing is saved then,
    /// so a half-restored state never replaces the saved one.
    pub(crate) restoring: bool,
    /// The folder the chat on screen works in, when it belongs to another project.
    pub(crate) chat_home: Option<PathBuf>,
    /// The chat list shows the chats of every project.
    pub(crate) all_chats: bool,
    /// The chat list shows the archived chats instead of the others.
    pub(crate) archive_shown: bool,
    /// What the chat list is searched for.
    pub(crate) chat_query: chat_marks::Query,
    /// The chat picked in the list with the arrow keys.
    pub(crate) list_at: Option<i64>,
    /// The chat to scroll the list to.
    pub(crate) list_reveal: Option<i64>,
    pub(crate) list_scroll: ScrollHandle,
    /// Every tag a chat has.
    pub(crate) chat_tags: Vec<String>,
    /// The chat's "Agent changed N files" panel shows only its header (setting `changes_folded`).
    pub(crate) changes_folded: bool,
    /// The Agent view: whether it is shown and what it remembers, and the JSON last written.
    pub(crate) agent_view: crate::agent_view::AgentView,
    pub(crate) agent_view_saved: String,
    pub(crate) agent_layout: Entity<gpui_kit::component::resizable::ResizableState>,
    pub(crate) agent_term_layout: Entity<gpui_kit::component::resizable::ResizableState>,
    /// Whether the editor shows the terminal, while the Agent view is on screen.
    pub(crate) editor_terminal: bool,
    /// The editor's side bar, while the Agent view is on screen (`sidebar` is the one shown).
    pub(crate) editor_sidebar: SidebarMode,
}

/// The app's data folder (database, account folders, skills, extensions).
pub(crate) fn data_root() -> PathBuf {
    crate::brand::data_dir().unwrap_or_else(|| PathBuf::from("."))
}

impl Workbench {
    /// `folder` is what the app was started with; it is opened instead of the last one.
    /// `with_files`: it was started with files of this computer, so no server is reconnected.
    /// `empty`: a new window, which starts without a folder.
    pub fn new(
        folder: Option<PathBuf>,
        with_files: bool,
        empty: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let root = data_root();
        let _ = std::fs::create_dir_all(root.join("accounts"));
        let _ = std::fs::create_dir_all(root.join("scratch"));
        let db = Db::open(&root.join("app.db")).expect("open database");

        let name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Account name (e.g. Work)"));
        let model_prefs = models::Prefs::load(&db);
        let chat_options = launch_chat::load(&db);
        let chat_modes = chat_mode::load(&db);
        let attempts = attempts_view::Attempts::new(&db, window, cx);
        let proofs = proof_view::Proofs::new(window, cx);
        let ssh_manual_hosts = db.list_ssh_hosts().unwrap_or_default();
        let term_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search the terminal output…"));
        let rf_input = cx.new(|cx| InputState::new(window, cx).placeholder("/path/on/the/server"));
        let rf_input_sub = rf_input.clone();
        let term_search_input_sub = term_search_input.clone();
        let settings = crate::settings::Settings::load(&db);
        let ext_root = root.join("extensions");
        let ext_git_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("https://github.com/user/my-extension")
        });
        let market = market::Market::new(window, cx);
        let ext_picker_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Run an extension command…"));
        let ext_picker_filter_sub = ext_picker_filter.clone();
        let theme_choice = db.get_setting("theme").ok().flatten().unwrap_or_default();
        let appearance = appearance::Appearance::load(&db);
        let account_colors = crate::account_colors::AccountColors::load(&db);
        let settings_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search settings…"));
        let settings_filter_sub = settings_filter.clone();
        let tool_input = cx.new(|cx| InputState::new(window, cx).placeholder("Bash(git status:*)"));
        let mcp = mcp_view::McpState::new(&db, &root, window, cx);
        let keymap = db
            .get_setting(crate::keymap::SETTING)
            .ok()
            .flatten()
            .map(|t| crate::keymap::Keymap::from_json(&t))
            .unwrap_or_default();
        crate::keymap::install(&keymap, cx);
        let keys_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Search shortcuts…"));
        cx.subscribe_in(&keys_filter, window, |_, _, ev: &InputEvent, _w, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        // While a shortcut is being recorded, the key press is taken before any binding runs.
        let me = cx.entity().downgrade();
        let key_capture = cx.intercept_keystrokes(move |ev, _window, cx| {
            let k = ev.keystroke.clone();
            me.update(cx, |this, cx| {
                if this.recording.is_some() {
                    cx.stop_propagation();
                    this.record_key(&k, cx);
                } else if !this.whats_new.is_empty() && k.key == "escape" {
                    cx.stop_propagation();
                    this.show_whats_new(Vec::new(), cx);
                }
            })
            .ok();
        });
        let host_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("user@host or user@host:2222"));
        let model_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter models…"));
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search chats…"));
        let chat_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 10)
                .submit_on_enter(true)
                .placeholder(next_idea::PLACEHOLDER)
        });
        let scm_prompt_a = cx.new(|cx| InputState::new(window, cx));
        let scm_prompt_b = cx.new(|cx| InputState::new(window, cx));
        let scm_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 6)
                .placeholder("Commit message")
        });
        let chat_scroll = ScrollHandle::new();
        let chat_log = {
            let wb = cx.entity().downgrade();
            let scroll = chat_scroll.clone();
            cx.new(|cx| chat_log::ChatLog::new(wb, scroll, cx))
        };
        let layout = cx.new(|_| Default::default());
        let term_layout = cx.new(|_| Default::default());
        let fs_input = cx.new(|cx| InputState::new(window, cx));
        let search_files_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search in files…"));
        let replace_input = cx.new(|cx| InputState::new(window, cx).placeholder("Replace with…"));
        cx.subscribe_in(&fs_input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.confirm_fs(window, cx);
            }
        })
        .detach();
        for input in [&scm_prompt_a, &scm_prompt_b] {
            cx.subscribe_in(input, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.scm_submit_prompt(window, cx);
                }
            })
            .detach();
        }
        cx.subscribe_in(
            &search_files_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => this.search_as_you_type(window, cx),
                InputEvent::PressEnter { .. } => this.run_search(window, cx),
                _ => {}
            },
        )
        .detach();

        // Enter sends; typing in the search box filters chats.
        cx.subscribe_in(
            &chat_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                match ev {
                    InputEvent::PressEnter {
                        shift: false,
                        secondary: true,
                    } => this.send_now(window, cx),
                    InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                    // Re-render so the `/skill` suggestions follow what is typed.
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &rf_input_sub,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.rf_go(window, cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &term_search_input_sub,
            window,
            |this, _, ev: &InputEvent, _window, cx| match ev {
                InputEvent::Change => this.run_term_search(cx),
                InputEvent::PressEnter { shift, .. } => this.step_term_search(!*shift, cx),
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &settings_filter_sub,
            window,
            |_, _, ev: &InputEvent, _w, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &ext_picker_filter_sub,
            window,
            |_, _, ev: &InputEvent, _w, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &search_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.list_at = None;
                    this.refresh_chats(cx);
                }
                InputEvent::PressEnter { .. } => this.open_listed(window, cx),
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &model_filter,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.pick_first_model(window, cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &name_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.add_account(store::Provider::Claude, window, cx);
                }
            },
        )
        .detach();

        let accounts_db = db.list_accounts().unwrap_or_default();
        let usages = db.list_usage().unwrap_or_default();
        let accounts: Vec<AccountRow> = accounts_db
            .into_iter()
            .map(|account| AccountRow {
                status: Status::Checking,
                usage: usages.iter().find(|u| u.account_id == account.id).cloned(),
                account,
            })
            .collect();
        let chats = db.list_chats().unwrap_or_default();
        let chat_tags = chat_marks::all_tags(&chats);
        let sub_parents = subagents::parents(&chats).collect();
        let allow_edits = db.get_setting("allow_edits").ok().flatten().as_deref() != Some("off");
        let workspace = db
            .get_setting("workspace")
            .ok()
            .flatten()
            .map(PathBuf::from)
            .filter(|p| !empty && p.is_dir() && settings.bool("restore_workspace"));

        let panel_order = db
            .get_setting(crate::layout::ORDER_SETTING)
            .ok()
            .flatten()
            .unwrap_or_default();
        let bars = bars_view::Bars::load(&db);
        let looks = looks_view::Looks::load(&db);
        let mut recent = crate::recent::parse(
            &db.get_setting(crate::recent::SETTING)
                .ok()
                .flatten()
                .unwrap_or_default(),
        );
        if recent.is_empty() {
            // Installs from before the list existed: start it with the last folder.
            if let Some(last) = db.get_setting("workspace").ok().flatten() {
                crate::recent::push(&mut recent, &last);
            }
        }

        let library_dir = root.join("skills-library");
        let library = Self::load_skill_library(&library_dir);
        let skill_sources = Self::load_skill_sources(&library, &library_dir);
        let git_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://github.com/user/skills"));
        let skills_off: HashMap<i64, HashSet<String>> = accounts
            .iter()
            .map(|r| {
                let off = db.disabled_skills(r.account.id).unwrap_or_default();
                (r.account.id, off.into_iter().collect())
            })
            .collect();

        let mut this = Self {
            db,
            root,
            screen: Screen::Workbench,
            sidebar: SidebarMode::Files,
            show_chat: true,
            layout,
            accounts,
            name_input,
            busy_login: None,
            chats,
            current: None,
            messages: Vec::new(),
            versions: Default::default(),
            files_recording: Vec::new(),
            chat_input,
            search_input,
            selected: None,
            open_chats: vec![chat_tabs::ChatTab {
                id: None,
                title: chat_tabs::NEW_CHAT.into(),
            }],
            parked: HashMap::new(),
            drafts_saved: HashMap::new(),
            fallback: focus::Fallback::new(window, cx),
            unread: HashSet::new(),
            runs: HashMap::new(),
            subs: HashMap::new(),
            sub_parents,
            open_groups: HashSet::new(),
            renaming: None,
            approvals: HashMap::new(),
            grants: HashMap::new(),
            idle_choices: HashMap::new(),
            chat_options,
            chat_modes,
            planning: false,
            summarizing: HashSet::new(),
            idea: None,
            idea_shown: None,
            computer: Default::default(),
            voice: Default::default(),
            assistant: Default::default(),
            attempts,
            new_chat_name: None,
            notice: String::new(),
            usage_card: false,
            chat_scroll,
            chat_log,
            chat_log_sig: 0,
            reply_copies: Default::default(),
            todos: HashMap::new(),
            todos_folded: false,
            allow_edits,
            changes: HashMap::new(),
            watches: HashMap::new(),
            slow_folders: Default::default(),
            change_notes: HashMap::new(),
            proofs,
            workspace: None,
            tree: HashMap::new(),
            expanded: HashSet::new(),
            tree_polling: false,
            preview_request: None,
            last_preview_at: None,
            tree_flat: Vec::new(),
            tree_scroll: UniformListScrollHandle::new(),
            chat_visible: chat::CHAT_WINDOW,
            git: None,
            git_polling: false,
            scm_input,
            scm_busy: false,
            scm_branches: Vec::new(),
            scm_remotes: Vec::new(),
            scm_stashes: Vec::new(),
            scm_tags: Vec::new(),
            scm_history: Vec::new(),
            scm_open: Default::default(),
            scm_prompt: None,
            scm_prompt_a,
            scm_prompt_b,
            scm_confirm: None,
            scm_amend: false,
            scm_push_after_add: false,
            scm_check_after: None,
            scm_remote_checks: Default::default(),
            cloning: false,
            pending_clone: None,
            scm_merge_prefilled: false,
            scm_reshow: None,
            attachments: Vec::new(),
            queued: Vec::new(),
            editing: None,
            composer: Default::default(),
            scm_ai_busy: false,
            scm_diff: None,
            code_apply: None,
            put_back: None,
            test_commands: None,
            info_notice: String::new(),
            tick_count: 0,
            palette_files: None,
            palette_locations: None,
            palette_picks: None,
            palette_symbols: None,
            go_to_line: None,
            side_pane: None,
            lsp: Default::default(),
            rename_box: None,
            save_as: None,
            blame: Default::default(),
            hints: None,
            suggestions: None,
            snippets: Default::default(),
            toast_since: Vec::new(),
            tabs: Vec::new(),
            active: 0,
            pending_close: None,
            closed_tabs: Vec::new(),
            editor_notice: String::new(),
            tree_selected: None,
            fs_prompt: None,
            remote_trash: None,
            file_clip: None,
            search_scope: None,
            pending_cwd: None,
            fs_input,
            search_files_input,
            search_hits: Vec::new(),
            search_note: String::new(),
            replace_input,
            replace_plan: None,
            replace_key: Default::default(),
            replace_undo: None,
            search_running: false,
            search_gen: Default::default(),
            search_query: String::new(),
            search_opts: Default::default(),
            search_found: None,
            recovery: Default::default(),
            zoom_wheel: 0.,
            pending_highlight: None,
            pending_jump: None,
            settings,
            ext_root,
            extensions: Vec::new(),
            ext: Default::default(),
            ext_review: None,
            ext_notice: String::new(),
            ext_git_input,
            ext_busy: false,
            ext_logs: HashMap::new(),
            ext_settings: Default::default(),
            market,
            ext_picker: false,
            ext_picker_filter,
            theme_choice,
            appearance,
            account_colors,
            tool_input,
            settings_filter,
            settings_tab: 0,
            update_status: Default::default(),
            whats_new: Vec::new(),
            usage_asked: HashMap::new(),
            usage_fetching: Default::default(),
            limit_resets: HashMap::new(),
            model_weeks: HashMap::new(),
            usage_read: HashMap::new(),
            usage_errors: HashMap::new(),
            usage_minute: 0,
            settings_inputs: HashMap::new(),
            settings_notice: String::new(),
            mcp,
            keymap,
            recent,
            recording: None,
            keys_notice: String::new(),
            keys_filter,
            _key_capture: key_capture,
            remote: None,
            overwrite_ok: None,
            mount: None,
            mounting: false,
            rf_session: None,
            login_host: None,
            remote_lost: false,
            root_on: HashSet::new(),
            rf_open: false,
            rf_dir: String::new(),
            rf_dirs: Vec::new(),
            rf_error: String::new(),
            rf_loading: false,
            rf_input,
            ssh_config_hosts: remote::read_user_config(),
            ssh_manual_hosts,
            ssh_status: Default::default(),
            host_input,
            hosts_notice: String::new(),
            model_prefs,
            cursor_models: Vec::new(),
            model_picker: None,
            model_error: String::new(),
            model_filter,
            palette: None,
            quit_armed: false,
            library,
            skill_sources,
            git_input,
            git_busy: false,
            git_found: Vec::new(),
            git_found_url: String::new(),
            import_source: None,
            import_replaces: false,
            skill_suggestions: Vec::new(),
            library_dir,
            skills_off,
            skill_preview: None,
            import_candidate: None,
            skills_notice: String::new(),
            terminal: None,
            term_tabs: Vec::new(),
            next_term_id: 0,
            term_search: None,
            term_search_input,
            rf_selected: None,
            show_terminal: false,
            term_split: Default::default(),
            term_split_hint: None,
            term_area: Bounds::default(),
            term_layout,
            welcome_chat: false,
            panel_drag: None,
            dock_states: [
                cx.new(|_| Default::default()),
                cx.new(|_| Default::default()),
                cx.new(|_| Default::default()),
            ],
            layout_sig: String::new(),
            panel_order,
            sidebar_wanted: false,
            sidebar_closed: false,
            zen: None,
            panes: panes::Panes::new(cx),
            bars,
            looks,
            project_look: Default::default(),
            shown_panels: Vec::new(),
            panel_rects: Vec::new(),
            dock_area: Bounds::default(),
            drop_target: None,
            dragging_tab: None,
            dragging_term: None,
            term_order: Vec::new(),
            session_saved: Default::default(),
            chat_home: None,
            all_chats: false,
            archive_shown: false,
            chat_query: Default::default(),
            list_at: None,
            list_reveal: None,
            list_scroll: ScrollHandle::new(),
            chat_tags,
            restoring: false,
            changes_folded: false,
            agent_view: Default::default(),
            agent_view_saved: String::new(),
            agent_layout: cx.new(|_| Default::default()),
            agent_term_layout: cx.new(|_| Default::default()),
            editor_terminal: false,
            editor_sidebar: SidebarMode::Files,
        };
        this.changes_folded = this
            .db
            .get_setting("changes_folded")
            .ok()
            .flatten()
            .as_deref()
            == Some("on");
        // Warn before closing the window with unsaved edits (a second close discards).
        let me = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            me.update(cx, |this, cx| {
                let close = this.should_close(cx);
                if close {
                    this.save_session(window, cx);
                }
                close
            })
            .unwrap_or(true)
        });
        this.open_from_notifications(window, cx);
        this.check_all_accounts(window, cx);
        // Usage changes while you work elsewhere (other tools share the account): ask again now and then.
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(180))
                .await;
            if this
                .update_in(cx, |this, window, cx| this.refresh_usage(None, window, cx))
                .is_err()
            {
                break;
            }
        })
        .detach();
        // New files from a `git pull`, a build or another tool show up without a manual refresh.
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(2000))
                .await;
            if this
                .update_in(cx, |this, window, cx| this.tick(window, cx))
                .is_err()
            {
                break;
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1000))
                .await;
            let alive = this.update(cx, |this, cx| {
                this.expire_toasts(cx);
                this.tick_chat(cx);
                this.keep_replies(cx);
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
        this.sync_all_skills(window, cx);
        let _ = this.db.prune_tool_details(tool_card::MAX_KEPT);
        this.prune_file_versions(cx);
        // Developer aid: `SENNIT_CHAT=<id>` opens that chat at startup.
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if let Some(id) = std::env::var("SENNIT_CHAT")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
        {
            this.select_chat(id, window, cx);
            this.show_chat_pane();
        }
        // Developer aid: `SENNIT_SIDEBAR=git` (or `clone`) starts with the Source Control panel open.
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        match std::env::var("SENNIT_SIDEBAR").as_deref() {
            Ok("git") => this.show_source_control(window, cx),
            Ok("clone") => this.scm_open_clone(window, cx),
            _ => {}
        }
        // Developer aid: `SENNIT_OPEN_DIR=/folder` opens its files one by one (like clicking
        // through the tree), for timing with `SENNIT_PROFILE=1`.
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if let Ok(dir) = std::env::var("SENNIT_OPEN_DIR") {
            let (mut files, _) = crate::workspace::list_files(std::path::Path::new(&dir), 400);
            files.retain(|p| {
                matches!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("rs" | "toml" | "md" | "json" | "lock" | "txt")
                )
            });
            files.truncate(60);
            eprintln!("[perf] series: {} files", files.len());
            cx.spawn_in(window, async move |this, cx| {
                for f in files {
                    let ms = std::env::var("SENNIT_OPEN_INTERVAL_MS")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(400);
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(ms))
                        .await;
                    eprintln!("[perf] opening {}", f.display());
                    if this
                        .update_in(cx, |this, window, cx| {
                            // Like a single click in the tree (a preview).
                            this.open_preview(f, window, cx)
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        // Developer aid: `SENNIT_OPEN=/path/to/file` opens a file at startup.
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if let Ok(spec) = std::env::var("SENNIT_OPEN") {
            let (path, line) = match spec.rsplit_once(':') {
                Some((p, l)) if l.parse::<usize>().is_ok() => {
                    (p.to_string(), l.parse::<usize>().ok())
                }
                _ => (spec.clone(), None),
            };
            this.open_file_at(
                PathBuf::from(path),
                line.map(|l| l.saturating_sub(1)),
                window,
                cx,
            );
        }
        // Developer aid: `SENNIT_PANE="python demo.py"` starts that program in the pane.
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if let Ok(command) = std::env::var("SENNIT_PANE") {
            this.start_pane(panes::Spec::from_line(&command), window, cx);
        }
        this.system_appearance(window.appearance(), cx);
        cx.observe_window_appearance(window, |this, window, cx| {
            this.system_appearance(window.appearance(), cx)
        })
        .detach();
        this.apply_settings(window, cx);
        this.load_project_look(cx);
        this.load_background_picture(cx);
        this.background_window_active(window.is_window_active(), cx);
        cx.observe_window_activation(window, |this, window, cx| {
            this.background_window_active(window.is_window_active(), cx)
        })
        .detach();
        this.reload_extensions(window, cx);
        if this.settings.bool("check_updates") {
            this.check_for_updates(false, window, cx);
        }
        // Developer aids: install an extension folder / pick a theme without clicking.
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if let Ok(dir) = std::env::var("SENNIT_EXT_INSTALL") {
            let report = ::extensions::inspect_dir(std::path::Path::new(&dir));
            match report.package {
                Some(pkg) => {
                    if let Err(e) = ::extensions::install(&pkg, &this.ext_root, None) {
                        eprintln!("extension install failed: {e}");
                    }
                    this.reload_extensions(window, cx);
                }
                None => eprintln!("extension rejected: {:?}", report.errors),
            }
        }
        // Shows the install review of a folder, as "From folder…" does after picking it.
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if let Ok(dir) = std::env::var("SENNIT_EXT_REVIEW") {
            let report = ::extensions::inspect_dir(std::path::Path::new(&dir));
            this.set_review(report, None, None);
        }
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if let Ok(t) = std::env::var("SENNIT_SETTINGS_TAB") {
            this.settings_tab = t.parse().unwrap_or(0);
        }
        // Imports a saved look, as "Import…" does after picking the file.
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if let Ok(file) = std::env::var("SENNIT_IMPORT_LOOK") {
            this.import_look(file.into(), cx);
        }
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if let Ok(t) = std::env::var("SENNIT_THEME") {
            this.theme_choice = t;
            this.refresh_look(cx);
        }
        let local = folder.is_some() || with_files;
        if let Some(dir) = folder.or(workspace) {
            this.open_local(dir, window, cx);
            this.lsp_sync(window, cx);
        }
        if !empty {
            this.restore_new_chat_draft(window, cx);
        }
        if this.settings.bool("restore_workspace") && !empty {
            let mut session = this.load_session(this.project().as_deref());
            match this.last_remote().filter(|_| !local) {
                Some(last) => {
                    let files = session.clone();
                    session.tabs.clear();
                    this.restore_session(session, window, cx);
                    this.restore_remote(last, files, window, cx);
                }
                None => this.restore_session(session, window, cx),
            }
        }
        // After the editor's own state is back: the view that was on screen last.
        this.load_prompts();
        let saved = this.db.get_setting(crate::agent_view::SETTING);
        this.agent_view_saved = saved.ok().flatten().unwrap_or_default();
        this.agent_view = crate::agent_view::AgentView::from_json(&this.agent_view_saved);
        // Files it was started with are opened in the editor.
        if std::mem::take(&mut this.agent_view.active) && !with_files {
            this.enter_agent_view(window, cx);
        }
        this.whats_new = crate::whats_new::take_unseen(&this.db, crate::update::CURRENT);
        this.start_recovery(window, cx);
        this.inspect_all_attempts(window, cx);
        let data = this.root.clone();
        std::thread::spawn(move || {
            crate::proof::clean_up(&data);
            crate::update::clean_up(&data.join("updates"), crate::update::CURRENT);
        });
        // Developer aids for screenshot checks: open the palette / run a search at startup.
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        match std::env::var("SENNIT_SCREEN").as_deref() {
            Ok("skills") => this.screen = Screen::Skills,
            Ok("accounts") => this.screen = Screen::Accounts,
            Ok("hosts") => this.screen = Screen::Hosts,
            Ok("settings") => this.screen = Screen::Settings,
            Ok("extensions") => this.show_extensions(cx),
            Ok("agent") => this.enter_agent_view(window, cx),
            Ok("attempts") => this.open_attempts(window, cx),
            // Opens the remote folder dialog against a host that does not exist (layout check).
            Ok("rfdialog") => {
                if let Ok(t) = remote::Target::alias("devbox") {
                    let dir = remote::control_dir(&this.root);
                    let session = std::sync::Arc::new(remote::Session::new(t, dir));
                    this.open_remote_dialog(session, "~".into(), window, cx);
                }
            }
            Ok("chats") => {
                this.sidebar = SidebarMode::Chats;
                if let Some(id) = this.chats.first().map(|c| c.id) {
                    this.select_chat(id, window, cx);
                }
            }
            _ => {}
        }
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if std::env::var_os("SENNIT_TERMINAL").is_some() {
            this.toggle_terminal(window, cx);
            // `SENNIT_TERMINAL=split` also opens a second terminal beside it.
            if std::env::var("SENNIT_TERMINAL").as_deref() == Ok("split") {
                this.split_terminal(window, cx);
            }
            if let Ok(cmd) = std::env::var("SENNIT_TERMINAL_RUN") {
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    this.update(cx, |this, _| {
                        for p in this.terminal.iter().chain(this.term_tabs.iter()) {
                            p.write_line(&cmd);
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if std::env::var_os("SENNIT_PALETTE").is_some() {
            this.toggle_palette(window, cx);
        }
        #[cfg(debug_assertions)] // developer aid: compiled out of release builds
        if let Ok(q) = std::env::var("SENNIT_SEARCH") {
            this.search_files_input
                .update(cx, |s, cx| s.set_value(q, window, cx));
            this.focus_search(window, cx);
            this.run_search(window, cx);
        }
        this
    }

    pub(crate) fn status_label(&self, id: i64, now: i64) -> Option<usage::Effective> {
        self.accounts
            .iter()
            .find(|r| r.account.id == id)?
            .usage
            .as_ref()
            .map(|u| usage::effective(u, now))
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _t = crate::perf::timer("render (whole workbench)", 4);
        self.settle_zen(window, cx);
        self.sync_chat_log(cx);
        self.return_focus(window, cx);
        #[cfg(debug_assertions)]
        if std::env::var_os("SENNIT_PROFILE").is_some() {
            // Time from this render to the start of the next frame: layout, paint and present.
            let t0 = std::time::Instant::now();
            let min_ms: u128 = std::env::var("SENNIT_FRAME_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(30);
            window.on_next_frame(move |_, _| {
                let ms = t0.elapsed().as_millis();
                if ms >= min_ms {
                    eprintln!("[perf] frame after render took {ms} ms");
                }
            });
        }
        let terminal_open = self.show_terminal && self.terminal.is_some();
        let chat_open = self.chat_visible();
        let theme = cx.theme().clone();

        let main: AnyElement = match self.screen {
            Screen::Accounts => self.view_accounts(window, cx).into_any_element(),
            Screen::Skills => self.view_skills(window, cx).into_any_element(),
            Screen::Hosts => self.view_hosts(window, cx).into_any_element(),
            Screen::Settings => self.view_settings(window, cx).into_any_element(),
            Screen::Extensions => self.view_extensions(cx).into_any_element(),
            Screen::Attempts => self.view_attempts(cx).into_any_element(),
            Screen::Workbench if self.agent_view.active => {
                self.view_agent(terminal_open, window, cx)
            }
            Screen::Workbench => self.view_docked(chat_open, terminal_open, window, cx),
        };

        let zen = self.zen_shown();
        let main = self.beside_pane(main, window, cx);
        let rail = (!zen && self.settings.bool("show_rail"))
            .then(|| self.view_rail(cx).into_any_element());
        let (rail_left, rail_right) = match self.rail_on_right() {
            true => (None, rail),
            false => (rail, None),
        };
        // Without its title bar a window can only be left this way when it fills the screen.
        let titlebar = (!zen || !window.is_fullscreen())
            .then(|| self.view_titlebar(window, cx).into_any_element());
        let status_bar = !zen && self.settings.bool("show_status_bar");
        let main_pane = div().flex_1().min_w_0().h_full().child(main);
        let root = div().id("workbench").key_context("Workbench");
        let root = editor_cmds::register(root, cx);
        let root = snippet_stops::register(root, cx);
        let root = suggestions::register(root, cx);
        let root = save_as::register(root, cx);
        let root = blame::register(root, cx);
        let root = zen::register(root, cx);
        let root = panes::register(root, cx);
        let root = rail::register(root, cx);
        let root = composer_menu::register(root, cx);
        let root = chat_find::register(root, cx);
        let root = chat_marks::register(root, cx);
        let root = chat_keys::register(root, cx);
        let root = chat_mode::register(root, cx);
        let root = context::register(root, cx);
        let root = second_opinion::register(root, cx);
        symbols::register(
            appearance::register(signature::register(lsp_glue::register(root, cx), cx), cx),
            cx,
        )
        .on_action(cx.listener(|this, _: &Save, window, cx| this.save_active(window, cx)))
        .on_action(cx.listener(|this, _: &OpenFolder, window, cx| this.pick_folder(window, cx)))
        .on_action(cx.listener(|this, _: &OpenFile, window, cx| this.pick_files(window, cx)))
        .on_action(cx.listener(|this, _: &NewWindow, _w, cx| this.new_window(None, cx)))
        .on_action(cx.listener(|this, _: &OpenFolderInNewWindow, window, cx| {
            this.pick_folder_for_new_window(window, cx)
        }))
        .on_action(cx.listener(|this, _: &CloseFolder, window, cx| this.close_folder(window, cx)))
        .on_action(
            cx.listener(|this, _: &ToggleAgentView, window, cx| this.toggle_agent_view(window, cx)),
        )
        .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
            // The files are out of sight there; the chat is what is open.
            if this.agent_view.active && this.screen == Screen::Workbench {
                this.close_chat_tab(this.current, window, cx);
                return;
            }
            if let Some(i) = this.focused_tab(window, cx) {
                this.close_tab(i, window, cx);
            }
        }))
        .on_action(
            cx.listener(|this, _: &ReopenClosedTab, window, cx| this.reopen_closed_tab(window, cx)),
        )
        .on_action(cx.listener(|this, _: &CloseOtherTabs, window, cx| {
            if let Some(i) = this.focused_tab(window, cx) {
                this.close_tabs(files::CloseWhich::Others(i), cx);
            }
        }))
        .on_action(cx.listener(|this, _: &CloseSavedTabs, _w, cx| {
            this.close_tabs(files::CloseWhich::Saved, cx)
        }))
        .on_action(
            cx.listener(|this, _: &CloseAllTabs, _w, cx| {
                this.close_tabs(files::CloseWhich::All, cx)
            }),
        )
        .on_action(
            cx.listener(|this, _: &TogglePalette, window, cx| this.toggle_palette(window, cx)),
        )
        .on_action(cx.listener(|this, _: &NewChatAction, window, cx| this.new_chat(window, cx)))
        .on_action(
            cx.listener(|this, _: &ToggleMicrophone, window, cx| {
                this.microphone_clicked(window, cx)
            }),
        )
        .on_action(
            cx.listener(|this, _: &ToggleAssistant, window, cx| this.toggle_assistant(window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &TalkToAssistant, window, cx| this.talk_to_assistant(window, cx)),
        )
        .on_action(cx.listener(|this, _: &NextChat, window, cx| this.cycle_chat(1, window, cx)))
        .on_action(
            cx.listener(|this, _: &PreviousChat, window, cx| this.cycle_chat(-1, window, cx)),
        )
        .on_action(cx.listener(|this, _: &CloseChatTab, window, cx| {
            this.close_chat_tab(this.current, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ToggleChatPane, _w, cx| this.toggle_chat_pane(cx)))
        .on_action(cx.listener(|this, _: &ToggleEdits, _w, cx| this.toggle_edits(cx)))
        .on_action(cx.listener(|this, _: &ShowAccounts, _w, cx| {
            this.screen = Screen::Accounts;
            cx.notify();
        }))
        .on_action(
            cx.listener(|this, _: &ToggleTerminal, window, cx| this.toggle_terminal(window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &NewTerminal, window, cx| this.restart_terminal(window, cx)),
        )
        .on_action(cx.listener(|this, _: &ZoomIn, _w, cx| this.zoom_editor(1, cx)))
        .on_action(cx.listener(|this, _: &ZoomOut, _w, cx| this.zoom_editor(-1, cx)))
        .on_action(cx.listener(|this, _: &ZoomReset, _w, cx| this.zoom_editor(0, cx)))
        .on_action(
            cx.listener(|this, _: &DisconnectRemote, window, cx| {
                this.disconnect_remote(window, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &ShowAttempts, window, cx| this.open_attempts(window, cx)))
        .on_action(cx.listener(|this, _: &ShowExtensions, _w, cx| this.show_extensions(cx)))
        .on_action(
            cx.listener(|this, _: &PickExtCommand, window, cx| this.open_ext_picker(window, cx)),
        )
        .on_action(
            cx.listener(|this, a: &crate::keymap::RunExtCommand, window, cx| {
                this.run_ext_shortcut(&a.id, window, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &ShowSettings, _w, cx| {
            this.screen = Screen::Settings;
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ShowHosts, _w, cx| {
            this.screen = Screen::Hosts;
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ShowSkills, window, cx| this.open_skills(window, cx)))
        .on_action(
            cx.listener(|this, _: &ShowFiles, _w, cx| this.show_sidebar(SidebarMode::Files, cx)),
        )
        .on_action(
            cx.listener(|this, _: &ShowChats, _w, cx| this.show_sidebar(SidebarMode::Chats, cx)),
        )
        .on_action(cx.listener(|this, _: &FindInFiles, window, cx| this.focus_search(window, cx)))
        .on_action(cx.listener(|this, _: &QuickOpen, window, cx| this.open_quick_open(window, cx)))
        .on_action(
            cx.listener(|this, _: &CloneRepository, window, cx| this.scm_open_clone(window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &NewFile, window, cx| this.begin_fs(FsKind::NewFile, window, cx)),
        )
        .on_action(
            cx.listener(|this, _: &ShowRemoteTrash, window, cx| this.show_remote_trash(window, cx)),
        )
        .on_action(cx.listener(|this, _: &NewFolder, window, cx| {
            this.begin_fs(FsKind::NewFolder, window, cx)
        }))
        .on_action(cx.listener(|this, _: &RenameEntry, window, cx| {
            // F2 in a code editor that has a language server renames the symbol.
            let in_editor = this
                .editor_with_focus(window, cx)
                .is_some_and(|i| this.server_for(&this.tabs[i].path).is_some());
            if in_editor && this.begin_rename_symbol(window, cx) {
                return;
            }
            this.begin_fs(FsKind::Rename, window, cx)
        }))
        .on_action(cx.listener(|this, _: &DeleteEntry, window, cx| {
            this.begin_fs(FsKind::Delete, window, cx)
        }))
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .bg(theme.background)
        .text_color(theme.foreground)
        .children(self.view_background_picture())
        .child(self.fallback.element())
        .children(titlebar)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .children(rail_left)
                .child(main_pane)
                .children(rail_right),
        )
        .children(status_bar.then(|| self.view_statusbar(window, cx)))
        .children(self.view_toasts(cx))
        .children(self.view_scm_diff_popup(window, cx))
        .children(self.view_code_apply(window, cx))
        .children(self.view_put_back(window, cx))
        .children(self.view_palette(window, cx))
        .children(self.view_go_to_line(cx))
        .children(self.view_rename_box(cx))
        .children(self.view_save_as(cx))
        .children(self.view_hints(window, cx))
        .children(self.view_suggestions(window, cx))
        .children(self.dev_search_preview(cx))
        .children(self.view_model_picker(window, cx))
        .children(self.view_remote_dialog(window, cx))
        .children(self.view_ext_picker(cx))
        .children(self.view_whats_new(window, cx))
    }
}

/// Which file operation the tree toolbar or palette asked for.
#[derive(Clone, Copy)]
pub enum FsKind {
    NewFile,
    NewFolder,
    Rename,
    Delete,
}
