# Architecture

## Principles

1. **CLIs, not APIs.** AI access goes through the vendors' official command-line tools run as
   subprocesses. No API keys, no direct HTTP to vendors, no token handling. Each account gets an
   isolated config directory (`CLAUDE_CONFIG_DIR` for Claude, `CODEX_HOME` for OpenAI Codex).
2. **The app owns the history.** SQLite is the source of truth for chats. A CLI's own session id is
   metadata for resuming on the same account only. Switching account starts a fresh CLI session
   seeded with a condensed transcript from our database. The same happens when the user picks a
   fresh start for a chat left idle past Claude's one-hour prompt cache (`workbench/idle.rs`);
   `chat_sessions` keeps each session's last use and size for that. It is never done unasked.
3. **Provider abstraction.** Everything provider-specific sits behind `AgentBackend` in `agents`,
   which emits a provider-neutral `AgentEvent` stream. The UI sees only events.
4. **CLI output is unstable.** Parsers are defensive (unknown events are ignored), isolated per
   provider, and tested with recorded, scrubbed fixtures.
5. **The UI thread never blocks.** A dedicated tokio runtime runs subprocesses and I/O; gpui tasks
   await results through `bridge::run`.

## Crates

| crate | role | depends on |
|---|---|---|
| `store` | SQLite schema, accounts, chats, settings. No UI/process code | rusqlite |
| `agents` | `AgentBackend`, Claude, Cursor and Codex adapters, transcript condenser, CLI discovery | tokio |
| `skills` | skill parsing/validation, bundled skills, folder/git import, per-account sync, project suggestions | |
| `terminal` | PTY + `vt100` emulation, snapshots, history search, mouse modes | portable-pty |
| `remote` | SSH hosts, remote file operations, search, connection checks, sshfs mounts | system `ssh` |
| `extensions` | manifest, install-time checks, SHA-256 integrity, `wasmi` sandbox runtime | wasmi |
| `desktop` | screen control: an MCP server over stdio with screenshot, mouse and keyboard tools | ashpd, enigo, xcap |
| `voice` | microphone, speech recognition (whisper.cpp), model download, reading aloud | whisper-rs, cc (build), cpal |
| `lsp` | language server client: finds installed servers, JSON-RPC over stdio, document sync, typed requests | tokio, lsp-types |
| `ui` | the gpui application; `workbench/` holds the views and state | all of the above |

`agents`, `store`, `skills`, `terminal`, `remote`, `extensions`, `desktop`, `voice` and `lsp` never depend on gpui.

## Editor features

Line commands (comment, duplicate, move, delete, Ctrl+D) are plain text functions in
`workbench/edit_ops.rs`, applied by `workbench/editor_cmds.rs` as one minimal replacement (one undo
step). They are bound in the `Input && mode == editor` key context only. The side pane
(`workbench/side_pane.rs`) shows a second open tab or a live Markdown preview; one editor state is
never drawn twice. Format document (`format.rs`) pipes the text through an installed formatter.

### Tabs, images and encodings

Tabs are read by `files::load_for_tab`. Image files (by extension, format checked from the
contents) become image tabs (`workbench/image_tab.rs`): the picture is drawn instead of the editor,
which stays empty and is never edited or saved (`save_tab`, the line commands, format and the gutter
skip them). Other files are decoded by `encoding.rs`: UTF-8 (with or without BOM), UTF-16 with a
BOM, a zero byte in the first 8 KB means binary (refused), anything else is read as Windows-1252,
whose 256 bytes all map to distinct characters, so an unedited file is saved back byte for byte.
`Tab.encoding` is used again on save; a character Windows-1252 cannot store stops the save, and the
status bar item switches the tab to UTF-8. Closed tabs (user closes only, not files that vanished)
are remembered with their cursor line for Ctrl+Shift+T, cleared when the folder changes host.

### Crash recovery

Unsaved edits (`recovery.rs`, `workbench/recover.rs`): every two seconds tabs with new unsaved edits
are copied to `<data>/unsaved/<instance>/` (readable by the user only), and copies of saved or closed
tabs are deleted. Each running app holds a file lock in its folder; at startup the folders nobody
holds (their app crashed) are taken over and their copies come back as unsaved tabs, those of files
on a server once it is connected. Quitting after the unsaved-changes warning deletes them.

### Starting with files and folders

Starting with paths (`launch.rs`): the first app to start holds `<data>/instance.lock`. A later start
with only files leaves a request in `<data>/open-requests/`, which the first app picks up (it looks
four times a second, unless it shows a folder on a server); without an answer in 1.5 s the new process
opens the files itself. A folder, a chat, or no arguments always starts a separate window. macOS sends
files through `on_open_urls` instead.

### Projects

Projects (`workbench/project.rs`): what is open belongs to the open folder. Its key is the local path,
or `ssh:<host>:<path>` on a server. Tabs, expanded folders and chat tabs are saved per key (setting
`session:<key>`; the plain `session` is the last one saved by any window and gives the window size).
Opening another folder saves the old project, closes its tabs (not those with unsaved edits or inside
the new folder) and brings back the new one's. Each window is its own process: "New window" starts the
program again, empty through `SENNIT_EMPTY_WINDOW`, or with a folder as argument. Settings that several
windows change, like the recent folders, are read again before they are written.

### Attempts

Attempts (`ui/attempts.rs` for git, UI-free; `ui/workbench/attempts_view.rs` for the page;
tables `attempt_groups` and `attempts`): the open folder's repository is snapshotted into a commit
with a temporary index (`add -A` respects `.gitignore`; the user's index, branch and HEAD are left
alone), pinned under `refs/sennit/attempts/<group>`, and checked out once per account as a
detached worktree in `<data>/attempts/<group>/<n>`. Each attempt is an ordinary chat whose turns
run in its worktree (`Workbench::attempt_dir_for`, used by `start_turn`). When a turn ends without
a pending approval, the copy is diffed against the snapshot (again with a temporary index, so
the agent's own commits and new files count) and the check command runs there through the system
shell with `CI=1`, in its own process group, stopped after 20 minutes. Keeping one applies its
binary patch to the user's folder with `git apply` after `--check`; if their files changed in the
same places it refuses and changes nothing. Keeping or discarding removes every worktree, the
pin and the group's folder; the chats stay in the history. Local folders only.

### Proof view

Proof view (`ui/proof.rs`, UI-free; `ui/workbench/proof_view.rs` for the bottom of the "Agent
changed N files" panel) tells which parts of a change the project's check notices. It snapshots the
folder like Attempts, makes one worktree in `<data>/proof/<name>`, and runs the check once as it is;
if that fails there are no marks. Then each part (a hunk the agent's CLI reported, or a whole new
file) is taken out alone, the check runs, and the part is put back. One copy is used for all, so
builds stay incremental.

- **Proven**: the check fails without it, twice in a row (some tests fail now and then). It only says that a test notices, not that
  the test is right. **Build only**: it fails because something no longer compiles or loads, with no sign of a failed test
  (`only_build_failed` goes by what the usual tools print; output it does not know counts as a test). **Loose**: it passes. **Not checked**: tests themselves,
  text files, comments, files git ignores, parts that no longer fit, and checks that hang.
- **Not read**: it passes without the part, and also with the whole file broken on purpose. Either no test uses the file, or the
  check never sees the copy (npm workspaces and `pip install -e` link back to the user's folder) or hides failures (a pipe). There is no
  "Take it out" then. This is tried after all parts, once per file in which the check noticed nothing.
- A check that fails can leave things behind (a database, a lock file) that make it fail from then on. So after each failure it runs with
  everything back in place, and only if that passes does the failure count. If not, the copy is made anew and the part is judged again
  there. If a new copy does not help (something was left outside it) or the check passes only once per folder, it ends with an error.
- A loose part is never removed by itself: it may be needed without the check noticing. Marks hold
  for one part at a time, so after "Take it out" the panel asks to check again.
- "Prove it" sends an ordinary message in the chat. That one turn keeps the changes and marks
  (`Proofs::turn_starts`), and when it ends only that part is checked again. Any other turn clears
  them. Marks are not stored.
- Git ignores installed packages, so the copy gets links to `node_modules` and `.venv`, unless the
  command installs packages itself (it would do so in the user's folder).
- A locked `<name>.lock` marks a copy as in use; `proof::clean_up` removes the ones a crashed app
  left, at startup. Local git folders only.

### Starting like `claude`

Starting like `claude` (`agents::options`, `ui/launch.rs`, `ui/workbench/launch_chat.rs`,
`ui/terminal_command.rs`): every option is looked up in one table that passes it on (paths made
absolute), ignores it, or refuses it with a reason (`--dangerously-skip-permissions`, `-p`, ...);
unknown options are refused. The accepted ones are stored per chat as JSON (`chats.options`) and
added to every turn of that chat on a Claude account; `--append-system-prompt` is joined with the
app's own appended text. Words that are not paths become the first message, sent once the account
check is done. Started from a terminal, the app opens the terminal's folder and restarts itself in the
background so the terminal is free (not in debug builds or the Flatpak); on Windows it attaches to
the parent console for help and errors.

### Indentation

Indentation (`indent.rs`): `load_for_tab` works out a `FileStyle`: `.editorconfig` first (local files),
then what the text shows, then the settings. It also carries `.editorconfig`'s trailing-whitespace and
final-newline rules for saving. The status bar shows it and can change it for the tab. An edited
`.editorconfig` applies to files opened (or reloaded) after that.

### Project search

Project search (`matcher.rs`, `workspace::search_files`): one `Matcher` (plain or regex, case, whole
word) is used line by line for searching, marking and replacing, so they always agree. Files are
walked with the `ignore` crate. On a server it is `grep` with the same switches (`-E` syntax), the
fixed list of skipped folders and no `.gitignore`.

### Language servers

Language servers (`workbench/lsp_glue.rs`): one per language family (`lsp::servers::server_key`),
started for the open local folder when a file of that language opens, and only if it is installed
(nothing is downloaded; remote folders get none). Each open file is synced with full-text changes
(debounced, and again before every request, so answers match the editor). The editor's own hooks
(`lsp_providers.rs`) provide completion (merged with extension completions), hover and go to
definition; problems go into the editor and the status bar, and the palette lists references and
problems. Rename opens affected files as tabs and edits them there unsaved, so nothing on disk
changes until the user saves. Server requests for edits (`workspace/applyEdit`) are refused.

## Chat flow

`send` stores the user message, then `start_turn` builds a `RunRequest` (account config dir,
prompt via stdin, resume id if the same account gave the last reply, working directory, edit
permission, command allow-list, standing instructions) and starts the backend. Events stream into
`on_agent_event`: text deltas, tool cards, file changes (with the original text for diffs and
revert), usage. If the account differs from the last assistant reply, the prompt carries a
transcript built by `agents::transcript` within a character budget.

### Several chats at once

Several chats can run at once (`workbench/chat_tabs.rs`). Running replies, refused commands,
one-turn permissions and file changes are kept per chat id (`runs`, `approvals`, `grants`,
`changes`), so events always land in their own chat, on screen or not. `current`, `messages`,
`selected` and the composer belong to the chat on screen; the others' draft, attachments and
account wait in `parked`. The account picked for a chat is stored in `chats.account_id`, and the
open tabs in the session, with their drafts and queued messages (`Session::unsent`). Closing a tab does not stop its reply. If two chats changed the same
file, reverting it takes out only that chat's parts instead of restoring the whole file.

A chat belongs to the project it was started in (`chats.folder`, `NULL` without one; it then joins the
project it is next used in). The Chats list shows the open project's chats, with a button for all of
them; without a folder it shows all. A chat of another local project keeps working in its own folder
(`other_folder_of`), also when it is opened or its queued messages are sent while another one is open.
Chats from before the column got the folder their agent last worked in.

A chat's title is the start of its first message and is only written then, so a name the user gives it
(`workbench/chat_rename.rs`) stays. Renaming does not move the chat in the list.

### Agent view

The window has two arrangements, switched in the title bar or with Ctrl+E: the editor with its docked
panels (`workbench/docking.rs`), and the Agent view (`workbench/agent_view.rs`) with the side bar
(the chats at first) on the left, the open chat in the middle (the terminal can sit under it) and the files it changed on the
right. Both show the same chats and use the same parts (`view_chat`, `view_sidebar`, `changes_panel`).

- Each keeps its own layout. The Agent view's is `ui/agent_view.rs`, one setting (`agent_view`) with
  which of the two is on screen, its panes, widths and terminal; the editor's stays in the session. So
  nothing done in one may change the other: `show_chat_pane` does nothing in the Agent view
  (`open_chat_pane` is the editor's panel itself), and `show_terminal` and `sidebar` belong to the one on
  screen, with the other's kept in `editor_terminal` and `editor_sidebar`, or in `AgentView`.
- The setting is written when something changes and again when a window closes, so the next start
  follows the window closed last. Starting with files opens the editor.
- Everything works in the Agent view, side bar, pages and terminal included. Only a file that really
  opened goes to the editor (`leave_agent_view`, called where its tab is made). Editor commands and the keyboard never reach a file out of sight.

### What's new after an update

`ui/whats_new.rs` holds the notes of each release, compiled in. At startup `take_unseen` compares the
running version with the setting `seen_version` and returns the notes in between, then stores the
version, so they come once. Without that setting, a database with accounts or a saved session is an install
from before 0.1.24 (current notes only), and an empty one is a first start (nothing shown).

### Stopped replies and errors

A reply that is stopped, or that the app closes on, ends in `Workbench::cut_off`: it stores the session
and a reply (just the mark if nothing was written), so the next message resumes that session. A new
session stopped before its first step is not kept, because the CLI cannot resume it. Errors are stored
in the chat as notes, so one that happened in the background can still be read.

### Questions during a reply

Claude asks while it works (`agents::permissions`, `RunRequest::ask`). It runs with `--permission-prompt-tool=stdio`, so a
call that needs permission arrives as a `control_request` (`AgentEvent::Asks`) and the CLI waits, without a time limit, for the
`control_response` that `RunInput::answer` writes. Several can wait at once, also from subagents. They are kept in
`ActiveRun::questions`; the oldest is shown above the composer (`question_bar`, `answer_question`).

- Removals are `ask` rules in `--settings` instead of `--disallowedTools`; these win over everything that is allowed. The CLI
  uses only one `--settings`, so a chat started with its own would lose them: such a chat uses the older way below.
- "Always" and "everything" are saved, and sent along as session rules so the same reply does not ask again.
- A question ignores answers for its first half second, so a double click does not answer the next one unread.
- `AskUserQuestion` and the plan tools come with the flag and need more than yes or no, so they are switched off.
- `claude::probe` looks for `--permission-prompts` in `claude --help`; older CLIs use the older way, as does the assistant on screen.

### Permissions and refused calls

Where Claude cannot ask during the reply (see above), what is not allowed is refused,
the agent is told to look for another way, and the `result` lists the refusals. The app then shows them in a bar
above the composer; allowing one resumes the session in a new run with the extra rules (`Grants`).

- "Run commands without asking" (on by default) allows `free_tools`: commands, the web, and the file tools, because the
  CLI otherwise refuses every file outside the project. Changing files also needs "Agent may edit files".
- "Allow everything" in the bar switches that on, and also saves a rule for a refused tool it does not cover (for an MCP
  tool, its whole server).
- Deny rules stop removals in every mode. The CLI refuses a whole command if any part of it matches.
- The CLI protects some files (`.git`, `.claude`) whatever the rules say. If a call the user just allowed is refused
  again, the bar says so and offers no more buttons (`refused_again`).
- When other tools worked after the refusal (`worked_around`), the bar only says the agent went on, not that it
  reached the goal, and saving a rule does not run anything again.

### Queue and "send now"

Messages written while a reply runs: Enter queues them (`Workbench::queued`, per chat); a chat's next one is sent when its reply finishes normally, also in the background (not after an
error, a stop, or while a refused command waits for an answer). Ctrl+Enter ("send now") hands
it to the running turn: Claude runs with `--input-format=stream-json --replay-user-messages` and
stdin left open (`process::spawn_cli_steerable`, `RunInput`), the CLI takes the message in at its
next step and echoes it, which becomes `AgentEvent::InputUsed`. The UI then saves the reply so
far, then the message, and keeps streaming into a new reply. A message that arrives as the turn
ends makes the CLI start another turn; the run waits for it (up to 20 s) before `Done`. Messages
never read go back to the front of the queue. Cursor and Codex cannot take input mid-turn, so
"send now" stops the reply and sends the message. `/skill` messages always queue (the CLI
echoes them expanded, so they cannot be matched).

### Subagents

Subagents (Claude): each one gets a chat of its own inside the chat that started it
(`chats.parent_id`, deleted with it), listed under it like files in a folder and read-only
(`workbench/subagents.rs`). `claude/subagents.rs` in `agents` tells their messages apart by
`parent_tool_use_id` and turns them into `SubagentStarted`, `Subagent` and `SubagentDone`; a
subagent's own subagents end up in the same list. What a subagent does is stored as it happens,
and its file edits join the main chat's changes (shown from the tool call; the CLI gives no
original text for them, so they cannot be undone there). Subagents in the background outlive the
reply: `process::Steering` then reports `TurnDone` instead of `Done` and keeps the CLI running,
which replies again as they report back. The run ends once none is left. Meanwhile messages go
straight to the main agent. Stopping the chat stops its subagents. `--forward-subagent-text` is
only passed when `claude --help` lists it (`claude::probe`, at startup). A subagent is known by its
task id, not by the call that started it: `SendMessage` gives a finished one more work under a new
call id, while its messages keep the first one (also in a resumed session). One that is stopped still
sends a message or two after its end; those are skipped. Either one taken for a new subagent would
leave an empty chat and a run that never ends.

### Background shell commands

Background shell commands (Claude) keep the run going the same way. The CLI lists the running ones in
`background_tasks_changed`, which becomes `AgentEvent::BackgroundCommands`; a subagent's own commands
are left out, they end with it. When one ends, the CLI starts a turn to report it. Until then the chat
says what it waits for and takes messages, also `/skill` and the CLI's own commands. A run cannot change
its account, model, effort or permissions, so a message sent after changing one of those starts a new run
(`run_outdated`), and so does allowing a refused command; both end what runs in the background.

Killing the CLI would leave its commands running with nobody watching. A CLI that has some is therefore
sent SIGTERM when its `Run` is dropped (Stop, `/clear`, deleting the chat), which makes it end them, and
killed only after 5 s. Windows has no such request, so there the CLI is killed and a command can live on.
Quitting asks every running CLI to end (`agents::end_all`), or it would work on unseen; what the replies
wrote so far is stored first (`save_running`). A turn that ends without a word is stored as a note, not as
an empty reply, so the message counts as unanswered and can be retried.

If a run was still cut off (a crash), the resumed CLI first reports the lost command as a turn of its own,
with an empty `result` (`origin.kind` is `task-notification`, `num_turns` 0), before it reads the prompt.
`claude/subagents.rs` skips that result; taken as the end of the turn, it would lose the message.

### Attachments and images

Attachments (files dragged onto the composer, or images pasted into it) are named in a closing
note on the user message; the agent reads files itself. Pasted images are saved by
`workbench/pasted.rs` into `<data>/pasted-images/` (scaled to at most 2000 px and 3.75 MB, PNG or
JPEG). When a turn starts, the image attachments of that message (PNG, JPEG, GIF, WebP) go into
`RunRequest.images` and are left out of the note: Claude receives them inline as base64 image
blocks in a `--input-format=stream-json` user message (`agents::images`), Codex as
`--image=<path>` arguments. Cursor has no image input, so it keeps the paths in the note.

### MCP servers

MCP servers added in Settings (`agents::mcp`, UI in `workbench/mcp_view.rs`, saved as JSON in
the `mcp_servers` setting) are written to `<data>/mcp/claude.json` (mode 0600, atomic) and passed
to Claude as `--mcp-config=<file>`, on top of whatever each account configured itself. The app
never talks to a server; the CLI starts and calls them. Their tool calls go through the same
ask-after-the-turn flow as commands unless the server is marked "No asking" (`mcp__<name>` in
`--allowedTools`). Cursor and Codex are not given these servers: they use their own MCP setup.
"Find servers on this PC" (`agents::mcp::discover`, off the UI thread) reads only the MCP part of
other programs' configs (Claude Desktop, `~/.claude.json`, Cursor, VS Code, Windsurf, Gemini CLI,
and the open project's `.mcp.json` / `.cursor/mcp.json` / `.vscode/mcp.json`), never writes to
them, and adds nothing until the user clicks Add on a listed server.

## Computer use

Computer use (`desktop` crate, `workbench/computer.rs`): the monitor button in the composer lets Claude
see the screens and use the mouse and keyboard in that chat, after a question. The choice is kept in
memory only, for one chat at a time, and is part of `RunSetup`, so a change needs a new run. Claude gets
an extra `--mcp-config` (`RunRequest.mcp_own`) that starts this same program with `--computer-server <dir>`
(from a Flatpak: `flatpak run --command=sennit`), and an allow rule for its tools: a headless CLI cannot
ask per click. The server exits when its input closes, also in the middle of typing. The agent's
coordinates are pixels of the last screenshot (longest side at most 1568); the backends get fractions of a
screen, so display scaling stays in one place.

- Wayland (`linux/portal.rs`): one RemoteDesktop + ScreenCast session gives input and the screens'
  places; the video itself is never read. Pictures come from the Screenshot portal (the whole desktop, cut
  to the screen; the file it leaves in Pictures is deleted at once). The system asks twice on first
  use: remote control (remembered with a token in `<data>/computer/`) and screenshots (remembered by the system).
- X11 (`linux/x11.rs`), macOS and Windows (`native.rs`): `enigo` for input, the X server or `xcap` for
  pictures. macOS needs Accessibility and Screen Recording for Sennit.

## Voice

Voice (`voice` crate, `workbench/voice_view.rs`): the microphone button records until it is pressed again,
a speech model turns the sound into text on this computer, and the text goes into the
composer (`voice_send` sends it at once). With `voice_replies`, the reply to a spoken message is read
aloud: the text after the last tool call, without code and tables, by `espeak-ng`, `say` or Windows' speech.
`Voice.turn` goes up with every start and cancel, so late results are dropped. The model is downloaded to
`<data>/voice/` after a question and only kept if its SHA-256 is right. On x86 it needs AVX2.
`model::Model::for_language` picks the model: NVIDIA's Parakeet v3 for the 25 European languages it knows
and for `auto`, Whisper `small` for the rest (Turkish, Chinese, Japanese, Korean). On 25 Dutch and 25 English test recordings
Parakeet got 7% and 2% of the words wrong, Whisper `small` 21% and 6%, and it was 3 to 4 times as fast. `whisper-rs` has no
Parakeet, so `crates/voice/parakeet/` has its source, built on the engine that `whisper-rs-sys` links.

## Assistant on screen

Assistant on screen (`workbench/assistant.rs`, `assistant_view.rs`): a window of its own above all others,
which shows a round button or a bubble. All state and work are in the `Workbench`; the window only draws it
and passes clicks on. Its conversation is an ordinary chat, sent with `dispatch` in the background, plus
`assistant::NOTE` in the instructions. Folding and unfolding opens a new window, because not every system
can move one; the bubble measures itself and resizes its window, so nothing next to it is blocked.

- Window kinds: a layer surface on Wayland (the desktop knows its size without the 20 px shadow
  gpui-component adds, hence the odd margins; it sits in the top middle unless `assistant_side` says left or right), `PopUp` elsewhere. GNOME has no layer surfaces: there it is a
  normal window. X11 gives a `PopUp` no keyboard, so the text box is hidden.
- Listening ends by itself: `voice::Hearing` follows the loudness against that of the room; 0.9 s of quiet
  after speech sends it, 12 s without speech closes the microphone and ends the conversation. After a reply
  it listens again only with `assistant_listen` on (off by default), never while it works or speaks: it would hear itself.
- Quick way of working (`agents::pilot`, setting `assistant_quick`): one CLI is kept running (5 minutes after
  the last request) with its own short system prompt and no tools. It writes one command per line
  (`pilot/lines.rs`), and each is done the moment the line is complete, through the app's own
  `--computer-server` (`pilot/driver.rs`); after at most 8 it gets a new look at the screen. `instant.rs` does
  "scroll down", "new tab" or "open X" without a model. `agent "..."` hands the task to the full agent, which
  gets the conversation. For the rest of the app it is a `Run` like any other.
- Buttons by name (`desktop::apps`, tool `look`): on Linux programs tell their buttons and fields over the
  accessibility bus (AT-SPI), and a KWin script tells where windows are and which is in front. Pressing works in
  covered windows and leaves the mouse alone. The name decides what is pressed, not the number. The bus is
  switched on only while the server runs; a program's first list grows bit by bit, so the first look waits until
  it is settled. Chromium, Electron and games may tell nothing: then it goes by the picture and uses the mouse. Windows and macOS have
  no such list yet.
- Before pressing something called "Send", "Delete", "Buy" and the like (`lines::is_risky`), or Ctrl+Enter, the
  app itself asks, with Yes and No in the bubble. A yes counts once, for that button only. It goes by names, so it
  is a safety net and not a guarantee; the prompt tells the model to ask as well.
- Its own pointer (`workbench/pointer.rs`): a layer window over the screen that lets every click through and
  shows where it works; `show` only points. Without layer surfaces `show` moves the real mouse there.
- Moving the mouse over the bubble holds back what would move it (`Pilot::give_way`), so Stop can be reached.
  Keys go to the window in front, not to the bubble that has the keyboard (`Apps::take_keyboard`, KDE only).
- Shortcut (`desktop::hotkey`): held, letting go ends the sentence; pressed shortly, silence does. The GlobalShortcuts portal on Wayland, which needs an installed desktop entry
  and lets the user pick the keys; `global-hotkey` elsewhere. `sennit --talk` hands the same request to the
  running app through `launch.rs`.
- Permission to use the computer is asked in the bubble, kept in memory until it is closed, and moves along
  to its next conversation. The assistant is never put on screen at startup: the user opens it.
- Where the pointer can be read (not on Wayland), the server refuses the next action once the user moved the
  mouse, and tells Claude to stop.

## Remote (SSH)

All remote operations are one POSIX `sh` script piped to `ssh <host> sh -s`, so the remote
login shell never parses our quoting; file content travels base64-encoded; saves are atomic and
conflict-checked with a size+mtime stamp. Connections are shared through OpenSSH multiplexing
(`ControlMaster`) where it exists (Linux/macOS). Windows' OpenSSH lacks it: every operation opens
its own connection, so logins must be key/agent based. Anything interactive (password,
passphrase, host key) happens in a real terminal pane. For the AI on a remote folder, the folder
is mounted with `sshfs` and the local CLI runs inside the mount; agent paths are translated
back to server paths at the boundary.

## Extensions

A package is a folder with `extension.toml` (themes, snippets, commands, completions, an
optional `.wasm`). `extensions::inspect_dir` runs all install checks; `install` copies only the
checked files and records a hash that is re-verified on every load. The runtime instantiates the
module fresh per call with fuel and memory limits; host functions are gated by permissions and
only *collect* effects (notify, insert, file writes) that the app applies itself. See
[EXTENSIONS.md](EXTENSIONS.md) and [SECURITY.md](../SECURITY.md).

## Platform notes

Windows and macOS support is tracked in the README. Code that touches the OS is guarded with `cfg`
(Unix permissions and sockets, `/proc`, `fusermount`, symlinks) and has Windows/macOS
alternatives or a clear "unavailable". Remote paths are POSIX strings even on Windows: the
`remote` crate converts separators before a path reaches the server.
