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
| `voice` | microphone, speech recognition (whisper.cpp), model download | whisper-rs, cc (build), cpal |
| `lsp` | language server client: catalog and installer of servers, finds installed ones, JSON-RPC over stdio, document sync, typed requests | tokio, lsp-types, sha2, flate2, zip |
| `panes` | the user's pane programs: messages and their limits, `pane.toml`, the saved list, starting and ending them | `agents`, tokio, toml |
| `ui` | the gpui application; `workbench/` holds the views and state | all of the above |

`agents`, `store`, `skills`, `terminal`, `remote`, `extensions`, `desktop`, `voice`, `lsp` and `panes` never depend on gpui.

## Editor features

Line commands (comment, duplicate, move, delete, Ctrl+D) are plain text functions in
`workbench/edit_ops.rs`, applied by `workbench/editor_cmds.rs` as one minimal replacement (one undo
step). They are bound in the `Input && mode == editor` key context only. The side pane
(`workbench/side_pane.rs`) shows an open tab or a live Markdown preview. Format document (`format.rs`) pipes the text through an installed formatter.

### The same file in both halves
An editor state can be drawn only once, so `workbench/halves.rs` gives a file that both halves show a second editor, the mirror, for as long as they do.
`Tab.editor` stays the document: it alone is saved, copied for crash recovery and sent to the language server, and it holds the undo history.

- An edit in the mirror is repeated in `Tab.editor` as typed text, so that a word stays one undo step, and from there takes the usual way. A change of `Tab.editor` is
  shown in the mirror as one replacement. Both compare the texts first, so an echo ends there.
- Undo and redo in the mirror are sent to `Tab.editor`; the cursor they bring back goes to the mirror. Deleting in the mirror is undone one key press at a time.
- Moving a cursor ends an undo step, so `Tab.editor`'s own cursor is lent to the edits made in the mirror and put back a second later, or when that half is clicked.
- When one half goes to another file or closes, `Tab.editor` takes over the place of the half that stays. Code that works for the user asks `Tab::in_use()`,
  what feeds an editor (problems, options, hooks) goes through `Tab::editors()`.

### Keyboard focus
gpui sends shortcuts and dispatched actions to the focused element and its parents, and to the window's outermost element when nothing has the focus. That one is above the workbench, so its handlers would not run. `workbench/focus.rs` therefore keeps an invisible element that takes the focus at startup and whenever the focused field goes off screen. It remembers those fields and gives the focus back when a screen or panel change shows one again (back from Settings, for example). Do not make the workbench itself focusable: every click on a button would then take the cursor out of the text field in use.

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

### Untitled files and Save As

An untitled file (`untitled.rs`) is a normal tab whose `path` is a bare name (`Untitled-1`) instead of a full path;
`is_untitled` tells. What needs a file must ask it: such a tab is never read, watched, auto-saved, put in the
session or offered to the chat, and is only unsaved while it has text. It belongs to no folder, so it stays
open when the folder or server changes, and its crash copy names no server.
Save As (`workbench/save_as.rs`) writes a file that is not there yet with a call that cannot replace one
(`create_with`, `Session::write_new_file`), so the question "Replace it?" also comes when the file appeared a
moment ago; Enter does not answer it. Then the same editor becomes that file and keeps its undo history.
A file that is open with unsaved changes is not replaced.

### Terminals side by side

`Workbench::terminal` has the keyboard, `term_tabs` are the others, and `term_split.rs` holds which of them are on
screen and in what order. A tab that was not on screen takes the active one's place.

A shell starts once its pane has been drawn and measured (`Terminal::open`, then `start`): what it prints first is laid
out for the size it finds, and lines already printed are not wrapped again when that changes.

### Crash recovery

Unsaved edits (`recovery.rs`, `workbench/recover.rs`): every two seconds tabs with new unsaved edits
are copied to `<data>/unsaved/<instance>/` (readable by the user only), and copies of saved or closed
tabs are deleted. Each running app holds a file lock in its folder; at startup the folders nobody
holds (their app crashed) are taken over and their copies come back as unsaved tabs, those of files
on a server once it is connected. Quitting after the unsaved-changes warning deletes them.

Replies that are still being written lie in the same folder (`workbench/reply_copies.rs`), copied once a second when they changed:
the text, the lines of the tool calls (not their output) and the CLI's session. When a reply is stored its copy is deleted; the next start
puts what a crashed app left into its chat, as `cut_off` would have. A copy names the last message stored before it, so a reply that got
into the history after all is not added twice. Subagents' own chats are not copied.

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
if that fails there are no marks. Then each part (a piece of an edit or of a new
file) is taken out alone, the check runs, and the part is put back. One copy is used for all, so
builds stay incremental.

- Agents write several functions in one edit, so a tested one would vouch for its neighbours. `Hunk::split` cuts each reported
  hunk at blank lines followed by an outermost line, when it arrives (`apply_change`; not for prose). The "Change 1 of 2" list and undoing one
  change use the same pieces.
- A new file is cut the same way (`proof::pieces_of_new`), but only if its pieces can each be found in it and together make up all
  of it; otherwise it stays one part. When the agent edits the file again in the same reply, the pieces are made anew from what it
  holds then (`edited_new`). An edit in a later reply is added as it is, and the file counts as one part from then on.
- **Proven**: the check fails without it, twice in a row (some tests fail now and then). It only says that a test notices, not that
  the test is right. **Build only**: it fails because something no longer compiles or loads, with no sign of a failed test
  (`only_build_failed` goes by what the usual tools print; output it does not know counts as a test). **Loose**: it passes. **Not checked**: tests themselves,
  text files, comments, files git ignores, parts that no longer fit, and checks that hang.
- **Not read**: it passes without the part, and also with the whole file broken on purpose. Either no test uses the file, or the
  check never sees the copy (npm workspaces and `pip install -e` link back to the user's folder) or hides failures (a pipe). There is no
  "Take it out" then. This is tried once per file in which the check noticed nothing: after all parts, or already after two quiet ones if the file has
  more, which then need no check of their own.
- A check that fails can leave things behind (a database, a lock file) that make it fail from then on. So after each failure it runs with
  everything back in place, and only if that passes does the failure count. If not, the copy is made anew and the part is judged again
  there. If a new copy does not help (something was left outside it) or the check passes only once per folder, it ends with an error.
- A loose part is never removed by itself: it may be needed without the check noticing. Marks hold
  for one part at a time, so after "Take it out" the panel asks to check again.
- "Prove it" sends an ordinary message in the chat. That one turn keeps the changes and marks
  (`Proofs::turn_starts`), and when it ends only that part is checked again. Any other turn clears
  them. Marks are not stored.
- Git ignores installed packages, so the copy gets links to `node_modules` and `.venv`, unless the
  command installs packages itself (it would do so in the user's folder). `node_modules` is a folder of its own with a link to each
  package, so that what a check adds there (`.cache`, `.vite`) stays in the copy; those caches start empty. What it changes inside
  an installed package, or in `.venv`, still reaches the user's folder.
- Marks tell about the project as it was when the check began. Later edits make them outdated (`Outdated`): the marks go grey, the
  panel says which file it was, and a part that can no longer be found in its file becomes "not checked". Files saved in Sennit or by
  another chat are reported by `wrote_file`, prose left out. The files that have parts are also looked at every two seconds
  (`poll_proof`), by content, so other programs and git count too. Other files edited outside Sennit are not noticed.
- Changes made by shell commands are judged like reported ones (see "Changes the CLI does not report"). Deleted files, binary
  and very large ones are "not checked".
- On the Attempts page (`workbench/attempt_proof.rs`) it judges everything an attempt changed, taken from the attempt's diff
  (`proof::parts_of_patch`) and not from what the CLI reported. Attempts are judged one after the other. The result is forgotten when
  the attempt changes or is checked again, and is not stored.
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

### Source control

`ui/git.rs` (with `git/tags.rs` and `git/rewrite.rs`) wraps the system `git`, UI-free; the panel is
`workbench/scm*.rs`. What deletes or overwrites asks first through `ScmConfirm`. Git never waits for a
password or an editor: logins go to the terminal, and `GIT_EDITOR=:` keeps messages as they are.

- Rebase: HEAD is detached until it ends, so `GitStatus.rebasing` is only looked up then. Committing,
  pushing and switching are off meanwhile. Git swaps "ours" and "theirs" during a rebase;
  `resolve_conflict` takes "mine" and turns it around, so the buttons mean the same as in a merge.
- Force push: `plan_force_push` notes the remote branch's commit and which changes there are missing
  here. The question shows them, and the push carries exactly that commit as its lease, so a fetch in
  between cannot widen what the user agreed to. It never pushes to a branch with another name.

### Git blame
Off by default (setting `git_blame`). `git/blame.rs` runs `git blame --porcelain --contents -` with the editor's text on
stdin, so the lines fit what is on screen, saved or not; `workbench/blame.rs` shows the cursor's line in the status bar.
An answer belongs to one editor, edit count and last commit, and is asked for again when one of those changes: 0.4 s after the
last edit, and only one git at a time because it can take seconds. Until the new answer is there nothing is shown.
Clicking it opens the commit in the window Source Control uses.

### Highlighting

The grammars come with gpui-component, one Cargo feature each (`ui/Cargo.toml`); `workspace::language_name` picks one by
extension. `grammars.rs` adds those it lacks: AnTT and Blood from `ui/grammars/` (C, compiled by `build.rs`), and Rattle, which is
the Rust grammar under another name plus its own keywords, until it has a grammar.

### Language servers

Language servers (`workbench/lsp_glue.rs`): one per language family (`lsp::servers::server_key`),
started for the open local folder when a file of that language opens, if there is one
(remote folders get none). Each open file is synced with full-text changes
(debounced, and again before every request, so answers match the editor). The editor's own hooks
(`lsp_providers.rs`) provide completion, hover and go to definition, merged with what extensions
answer (see Extensions); problems go into the editor and the status bar, and the palette lists references and
problems. Rename opens affected files as tabs and edits them there unsaved, so nothing on disk
changes until the user saves (or auto save does).

Which one: `servers::find_for` takes the one the user installed through the app, else the first on `PATH`. It passes
over the `rust-analyzer` rustup leaves there when the real one was never added (`is_placeholder`).

Installing (`lsp::catalog`, `lsp::install`, `workbench/market.rs`): the Extensions page lists a catalog that is compiled in,
so opening it makes no connection. An entry is a file per system with its SHA-256 (fetched with `curl`), npm packages with exact versions
(install scripts off) or a Go program (built with `GOBIN` in our folder); entries that cannot be installed say how to. Everything goes
into `<data>/servers/<id>`: filled in a hidden folder next to it and renamed when complete, with the version in `sennit-version`
(without that file it does not count as installed). A different version in the catalog shows as an update; nothing is
updated by itself. The status bar's server entry opens the page at the right card, which shows the full error of a server that failed.

The list of suggestions is ours (`workbench/suggestions.rs`), because the component's draws a description at its full
height, which pushed the list to the top of the window. `Suggest` wraps an editor's completion source: it hands the answer
to the workbench and an empty one to the component, so that list never opens. Ours filters and sorts (servers may leave that to the
editor), narrows while a newer answer is on its way, and puts in what is picked: with the indentation of the line, the
server's changes elsewhere (an import), and tab stops. Servers are told we take snippets, so a call comes with its arguments.
`basics.rs` adds fixed code blocks per language (`assets/basics.json`, VS Code's snippet format, steps as tabs), left out where the server or
an extension has one of the same name. No AI is involved in any of this.

Quick fixes use the editor component's own menu (Ctrl+.); `LspCodeActions` fills it and
`Workbench::run_code_action` does the picked one: resolve it, make its edit, run its command.
Many servers do a command's work by asking us for an edit (`workspace/applyEdit`). Such a request
is passed on only while a command the user picked is running, and refused at any other time.
Every edit goes through `apply_workspace_edit`, which makes nothing at all when a file was edited
since the server was asked, or (for quick fixes) when it could only be made in part, for example
because it also creates a file.

Names (`workbench/symbols.rs`, `lsp::Symbol`): the outline of the open file (Ctrl+Shift+O) and a search through the whole project (Ctrl+T),
both shown in the palette. The outline is asked once and filtered here; the search asks every running server again as the query changes, drops
the answer to an older query, and puts exact names and names that start with the query first. No server is started for it, so a file of the
project has to have been open.

Parameter hints (`workbench/signature.rs`) open on the characters the server names, usually `(`
and `,`, and are asked for again on every cursor move; an empty answer closes them. The box is
placed while drawing, from the editor's caret of that same frame.

## Chat flow

`send` stores the user message, then `start_turn` builds a `RunRequest` (account config dir,
prompt via stdin, resume id if the same account gave the last reply, working directory, edit
permission, command allow-list, standing instructions) and starts the backend. Events stream into
`on_agent_event`: text deltas, tool cards, file changes (with the original text for diffs and
revert), usage. If the account differs from the last assistant reply, the prompt carries a
transcript built by `agents::transcript` within a character budget.

### Tool calls, thinking and to-dos
`ToolUse.input` and `ToolResult.output` carry what a call was given and gave back, `Thinking` the agent's thoughts and `Todo` changes to its list. `tool_text` caps each text at 32 KB (the start and, mostly, the end) and strips terminal colors. While a reply runs they live in `ToolCard` (`workbench/tool_card.rs`); at the end `save_tools` writes the lines as messages and the rest to the table `tool_details`, which is only read when a call is opened. `keep_tool_output` off keeps the lines but not the details; at startup the oldest details above 200 MB (`MAX_KEPT`) are dropped. What the agent types or sees through screen control is never put in a detail.

The log shows a run of three or more calls as one line (`tool_view.rs`, words from `tool_calls.rs`). What the user opened is remembered in `Opened`; `stored()` moves that from the running calls to the saved messages, so nothing closes when a reply ends.

With `code_previews` on, a finished edit (`Kind::Change` with a saved difference) is drawn as code instead (`workbench/edit_card.rs`, the lines and colors in `edit_preview.rs`) and stays out of the group. The lines are read when the call is first drawn, so its height is right at once; the colors are worked out in the background and only change how it looks. They belong to one highlight theme and are made again for another. The saved text does not say where one part of a change ends and the next begins, so parts of a file that are far apart show right below each other.

Claude's to-do tools are off without a terminal, so `CLAUDE_CODE_ENABLE_TODO_TOOLS=1` is set when `agent_todos` is on. They change one item at a time (`TodoChange`); the calls themselves are not shown or saved. The timers are redrawn once a second by `tick_chat`. The CLI does not send a command's output while it still runs.

A reply is one message, with its steps stored before it. `messages.answer_at` says where in the text the answer starts, which is after the last step (`reply_parts.rs`). What was said before that is drawn as a quote, muted and with a line beside it, also while the reply runs. It is one text either way, so searching and selecting need nothing special. Replies from before this column have 0 and show as they did.

### Acting on a reply
`reply_links::linkify` turns paths in a reply into links with our own scheme `sennit-file:` before the text is parsed; `linked_place` reads them back on a click, and everything else goes to the browser. Only words with a known file ending count as a path. The file is looked for in the chat's folder, then as the end of any path in the project (`with_reply_file` in `workbench/reply_acts.rs`; on a server only as written).

"Apply" picks the file from what the reply names before the block, nearest first, and takes the first one the block fits. `apply_code::apply` finds the lines the block is a new version of by comparing it with every stretch of the file; patches are matched by their text, since agents get line numbers wrong. A block that leaves code out ("... existing code ...") is refused. The change is always shown first and goes into the editor as one undo step; saving stays with the user's own setting.

The buttons for selected text act on the mouse press: pressing anywhere clears the selection, and the bar with it. The steps after a reply (`next_steps`) use the test command from the Proof view, or the same guess.

### The message box
`workbench/composer_menu.rs` draws the list above the message box for an `@word` or a `/command` and handles its keys by capturing the input's own actions (Up, Down, Enter, Tab, Escape) before the text box gets them; the plain logic is in `composer.rs`. The rows are worked out from the text and the cursor on every render, so there is no state to keep in step, only the selected row and which word Escape closed the list for. Files and folders are listed once per project (`Listed`), names come from the language servers after a short pause.

What a row adds is either an attachment (a path, or `path:from-to` for lines, which the agent reads itself) or text. Short text goes into the message as a code block; longer text is written to `chat-context/` in the data folder and attached, and files there older than 30 days are removed when a new one is written. Selected code is attached as lines only when the file is saved, since the agent reads the disk. "Fix with AI" writes the message and leaves sending to the user. Saved prompts are one JSON setting (`prompts`).

### Versions of a chat
Messages form a tree: `messages.parent_id` is the message before (0 for a first one) and `chats.head_id` the end of the version on screen. `Db::messages` walks from there to the start, so everything that reads a chat sees one version, in order. Editing or regenerating only moves the head back (`rewind_chat`); the next message then becomes a version beside the old one, and nothing is deleted. Moving the head forgets the CLI sessions, which hold other turns. `join_loose_messages` runs at every start: an app from before versions writes messages without a parent, and they go to the end of their chat.

`workbench/versions.rs` decides under which message `‹ 2/3 ›` goes (`place`), since a version can start with a tool call or a note that is not drawn. If the chat was gone back in and nothing took its place, a line below offers what was left. A new chat from a message (`branch_chat`) copies the messages; recorded files stay with the old chat.

### Putting files back
After a reply `workbench/file_versions.rs` records for each changed file what it held before and after: from the folder's `Baseline` (all that changed, whoever did it), and for files outside git or ignored by it from what the CLI reported. The table `file_versions` holds the hashes, `file-versions/` in the data folder the contents, once per content, 200 MB at most (`Contents::prune` at startup). Writing happens off the UI thread, except when the app closes during a reply.

Records are ordered by the newest message of the chat, over all versions, when the reply began. So "before message X" is, for each file, what the first record from X on had before, whatever version it came from; "after a reply" also takes files that only changed earlier, for when somebody else changed them since. `plan` compares that with the disk. A file that changed since, between replies, or may be someone else's is shown but not picked. `put_back` checks once more that the file is as it was shown, keeps what it holds now, and is itself recorded, which is what Undo on the note goes by. The next prompt tells the agent (`tell_agent`).

### Usage figures
`refresh_usage` (`workbench/accounts.rs`) asks each signed-in account's own CLI, without using tokens: Claude through `claude -p /usage`, OpenAI through `codex app-server` and its `account/rateLimits/read` (`agents/src/codex/usage.rs`). Cursor's CLI has no such thing. Both give a `UsageReport`. OpenAI's windows differ per plan, so they are placed by their length, and a window the account does not have is left out instead of shown empty.

### Long chats
The chat log is a cached view (`workbench/chat_log.rs`): it renders again only when `sync_chat_log` sees a change, or when it is scrolled. Even then only the messages within a screen of the visible part are drawn, plus the end of the chat (`workbench/chat_rows.rs`); an empty space of the same height stands in for the rest. Heights are taken over after each layout, from one message's top to the next, because gpui reports whole pixels and hundreds of rounded heights would add up. A message is measured by drawing it, so everything is drawn once after opening a chat, "Show earlier", or a change of width or font.

The parsed text of each message is kept by the log, since gpui forgets the state of what is not drawn. Messages holding a selection or the focus are always drawn, or copying after scrolling away would find nothing. Something new that changes how high a message is belongs in `Look`.

### Smooth replies
Text arrives in bursts, so the log shows it at an even pace, about a quarter of a second behind and in whole words (`Reveal` in `workbench/reveal.rs`), drawing itself every 33 ms while there is more; the text view fades new words in. A tool call shows once the text before it does. With the system's reduced motion everything shows at once.

`Follow` keeps the end in view: the log scrolls down in the same frame it grows in. It lets go as soon as the user moves up by any amount and takes hold again at the end. `scroll_chat_to_end` switches it on; opening a saved tool call switches it off, so that call stays in view.

### Finding your way in a chat
`workbench/chat_find.rs` holds the search bar and the jumps, as part of the log (`Finder`). It searches `wb.messages`: messages that were drawn as they look (`rendered_text`), the others by their source without bold and code marks, so a count can change slightly once older messages are loaded. The current hit is a message and a number in it, never an index alone. Going somewhere sets a target; `go_to` loads older messages if needed, and `reach_target` scrolls once all rows above are measured (`Rows::top_of`). The exact line comes from the text view (`reveal_range`, `on_reveal`).

Setting highlights draws the log again, so `Find::mark` only touches messages whose marks changed. A running reply is found once it is stored.

### Order in many chats
Pins and the archive are columns of `chats`, tags and bookmarks tables of their own (`chat_tags`, `bookmarks`). None of them counts as activity, so a chat keeps its place in the list. `add_message` takes a chat out of the archive when the user writes in it. `workbench/chat_marks.rs` decides what the list shows (`Scope`): the archive only when asked for, but a search always goes through it. `#tag` in the search box counts as a tag only if a chat has it (`Query`); pressing a tag just changes that text.

A bookmark belongs to a message in any version of a chat; `open_message` switches to that version first. Times are formatted in `chat_times.rs` in the local time zone. The line with a new day is part of the row below it, so the heights in `Rows` stay right.

### The chat from the keyboard
`workbench/chat_keys.rs`. While reading, the focus is on an element without a size in the log (`Reader`), so a click in the log does not take it from the message box. `step`, `bring` and `on_screen` decide where to go from the measured rows; the line beside the message in hand is drawn outside the row, so heights stay the same. Workbench actions reach the log deferred, because the log reads the workbench.

Everything else is a list in the palette (`open_picks`), built from the same functions the buttons call. A list can outlive what it was made for: answers check the id of the question (or the refused calls), queued messages their text and reverts their path before they act. For something that deletes, "No" comes first, so Enter alone never allows it.

### Colors of accounts
`account_colors.rs` keeps a color name per account id in the setting `account_colors`; the theme says what the name looks like. Messages only hold the account's name, so the log looks colors up by name, and a removed account's replies get the accent color. Removing an account also removes its color, because SQLite may give the next account the same id.

### Several chats at once

Several chats can run at once (`workbench/chat_tabs.rs`). Running replies, refused commands,
one-turn permissions and file changes are kept per chat id (`runs`, `approvals`, `grants`,
`changes`), so events always land in their own chat, on screen or not. `current`, `messages`,
`selected` and the composer belong to the chat on screen; the others' draft, attachments and
account wait in `parked`. The account picked for a chat is stored in `chats.account_id`, and the
open tabs in the session. Closing a tab does not stop its reply. If two chats changed the same
file, reverting it takes out only that chat's parts instead of restoring the whole file.

The changed files of a chat's latest reply (`workbench/kept_changes.rs`) are stored one by one as they come in (table
`changed_files`), read when the chat is first shown, and dropped when its next reply starts. The file's earlier content is not
stored (except for a deleted text file): it may have been edited since, so after a restart a revert goes by parts, and fails if one cannot be found. A new
file is removed only if nothing else is in it. Proof marks are not stored.

What was written but not sent (`workbench/drafts.rs`: text, attachments, queued messages, the message being edited) is stored with
its chat (table `drafts`, written on the 2 s tick when it changed) and read when the chat is first shown, so it does not depend on
tabs or on the setting that reopens folders. A new chat has no id yet: its draft is stored per project (setting `draft:<key>`). On
a switch it comes along, unless the other project has one of its own. `Session::unsent` is only read, from 0.1.24 and older.

A chat belongs to the project it was started in (`chats.folder`, `NULL` without one; it then joins the
project it is next used in). The Chats list shows the open project's chats, with a button for all of
them; without a folder it shows all. A chat of another local project keeps working in its own folder
(`other_folder_of`), also when it is opened or its queued messages are sent while another one is open.
Chats from before the column got the folder their agent last worked in.

A chat's title is the start of its first message and is only written then, so a name the user gives it
(`workbench/chat_rename.rs`) stays. Renaming does not move the chat in the list.

### Changes the CLI does not report

A CLI only reports what its own edit tool did, not what a shell command, a formatter or a hook changed. So the folder is looked at
before each reply and again after it (`ui/disk_changes.rs`, UI-free; `ui/workbench/found_changes.rs`), and the difference joins the
reply's changed files, marked "not reported".

- **Before** (`Baseline::take`, awaited before the CLI starts; 45 ms with 60,000 files): the repository's index is copied, and
  `ls-files -m -o --exclude-standard` lists what already differs from it. Only those files are read and kept in memory; the
  others are as the index says. **After** (`Baseline::scan`): the same call on the same copy, so commits, checkouts and `git add`
  by the agent change nothing about the comparison. The user's index, refs, stash and object store are only read.
- So a file the user had already changed is compared with their version, never with `HEAD`.
- It is skipped when the reply used only tools that read (`agents::only_reads`). A run that waits for background commands is
  looked at after each reply and at its end; a stopped one a moment after the stop.
- A file the CLI also reported stays one row. If taking the reported parts out of it gives the file from before, the report is
  complete and stays. If not, the row is replaced by the whole difference ("partly reported").
- **Whose change it is** cannot be read off the disk. A file saved, replaced or put back in Sennit during the reply, or reported by another
  chat, is compared with what that left (`wrote_file`), and a line below the list says so. If another chat used tools in the same
  folder, or the user moved files or used Source Control, the rows say "maybe not the agent" (`files_moved`, `tool_used`). Changes made
  outside Sennit, also in its terminal, cannot be told apart; the tooltip says that.
- **Undoing** (`Undo`): the whole file is put back only if its size and times are still those the reply left. Otherwise its
  parts are taken out, and if they cannot be found nothing is changed. A deleted file is written only where none is; a new one goes to the trash.
- Binary files, files over 512 KB and links are listed without differences. For binary files the earlier content is kept until Sennit closes.
  A move is a deleted and a new file.
- **Not covered**, and said below the list when the reply used other tools: folders without git or that git ignores, folders on a server,
  more than 3000 files that differ from the index, and folders where the first look takes over 2 s (not tried again for 10 minutes).
  Never listed: ignored files, submodules, files marked `skip-worktree` or `assume-unchanged`, names that are not UTF-8, and what
  happens in a reply that is still running when Sennit closes. At most 200 files are listed.

### Notifications

`workbench/notify.rs` posts a system notification (gpui's own API, so no extra crate) when a chat's reply
is over or failed, or the agent asks something, while the main window is not active. `on_agent_event`
only notes what happened; `notify_away` decides at its end, when it is known whether a queued message
already went out (then nothing is posted). A run that only waited for background work was reported when
its reply ended, and the chat in the assistant's bubble is left out. The notification holds the chat's
name and a fixed line, never text of the reply. A click brings the window forward with that chat.

- Windows shows none without an app id: `brand::WINDOWS_ID`, also on the installer's shortcuts.
- Linux cannot take a notification back or replace it, and the desktop may only mark the window
  as wanting attention after a click, because gpui does not pass on the click's activation token.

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

### Appearance
The default theme is `ui/assets/theme.json`, dark. The others (`themes.rs`) are short lists in `ui/assets/themes.json`: one color per plain name plus `cyan`; `Preset::every_color` works out the rest,
and tests check that no color of the default is left over and that text can be read. The choice is the setting `theme`: empty, `preset:<id>`, or `<extension>::<name>`. A code theme (`ui/assets/code_themes.json`, setting `code_theme`) replaces only the syntax colors: `with_code` moves a color away from the background until it can be read, and on a light background first flips light and dark grays.
On top of it Settings > Appearance (`workbench/appearance.rs`) stores only the colors that were changed
(`custom_colors`), and `theme::apply` works them into the theme's JSON, built-in or from an extension, before gpui-component reads it. `colors.rs` knows what each plain name
("Title bar and status bar") stands for: one pick sets several keys, some as a shade or a see-through version. A single key set under "Every single color" wins over those.
Whether the look counts as light or dark follows from how bright the window color is. The terminal gets its colors from the same file (`"terminal"`), as the global `TermColors`.
`refresh_look` is the only way to apply a look, and does nothing when it did not change.

Which theme that is: the one of the open project (`project_look:<project>`, which can also name an accent), else, with `follow_system`, `theme_light` or `theme_dark`, else `theme`.
Saved looks (`looks.rs`, setting `looks`) hold the theme choices, colors, picture and the settings in `looks::SETTINGS`; a new setting about looks belongs in that list. An exported file may come from anyone:
only known settings and valid colors are read from it, and its picture must decode before it is stored under `backgrounds/` with a name of our own.
Corners and row heights (`shape.rs`) are process-wide, because nearly every view needs them: write `.corners_md()` instead of `.rounded_md()`, and `shape::row(26.)` for a list row.

### Zen mode and the bars
Zen mode (`workbench/zen.rs`) only leaves the panels out while drawing (`zen_shown`), so there is no state to restore. What opens a panel calls `end_zen`. The title bar goes only when the window really fills the screen, otherwise it could not be moved or closed.
The items of the left bar and the status bar are in `bars.rs`; a new one goes in its list there and in `rail_look` and `rail_click` (`workbench/rail.rs`) or `view_statusbar`.
The left bar is saved as `files,-search,|,settings` (`rail_items`): `-` is hidden, `|` starts the bottom part. Without a `|`, as up to 0.1.30, every item is in its usual part. Its measures come from `RailShape`; the bar can be on the right too, so do not assume it is on the left.

The background picture (`background_picture`, `background_strength`) is read on a worker thread and drawn once, behind everything; with a picture the panels are painted see-through (`PANELS`),
but not menus, cards and the line numbers, because long lines scroll underneath those. The file is not copied: when it is gone, there is no picture.
A GIF or animated WebP (`moving_picture.rs`) is decoded up front to at most 20 frames a second and 256 MB in all (scaled down to fit, refused when too long). A timer (`player`) shows each frame when it is due,
not gpui's own playback, which redraws the window at the full rate of the screen. It runs only while the window is active; with "Play animation" off (`background_moves`) only the first frame is kept.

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
- `AskUserQuestion` comes the same way, with `Question::choices` filled. `workbench/choices.rs` shows its questions one at a
  time (`ActiveRun::forms` holds what was picked and typed) and sends `Answer::Choices`: the call's own input plus `answers`,
  keyed by the question's text, a list where several can be picked. Skipping is a "no" with its own message.
- The answers become the call's tool line (`You answered: …`). That line is part of the conversation: it is shown with tool
  calls hidden too, and goes into the transcript for another account.
- The plan tools come with the flag as well and are switched off.
- `claude::probe` looks for `--permission-prompts` in `claude --help`; older CLIs use the older way, as does the assistant on screen. A turn
  waits for the result (`start_turn`), or it could be refused things instead of asking.

### Permissions and refused calls

Where Claude cannot ask during the reply (see above), what is not allowed is refused,
the agent is told to stop there and say what it needs, and the `result` lists the refusals. The app then shows them in a bar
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
- Cursor has no such rules: "Cursor may run shell commands" (`--force`) allows every command, and without it the CLI
  refuses most of them without telling the model why. So each message then says so (`cursor::prompt`), or it keeps
  trying, and a note in the chat names the setting, once per chat (`explain_refused_commands`).

### Ask, Plan and Edit
`agents::Mode`, stored per chat in `chats.mode` (nothing for Edit); `workbench/chat_mode.rs`. `RunRequest::mode` makes a turn read-only:

- Claude runs with `--permission-mode default`, the edit tools in `--disallowedTools`, only `reading_tools` allowed, and without the user's saved rules for other tools or the chat's own `--permission-mode` and `--allowedTools`. The CLI lets commands through that it knows only read and asks about the others; "always" and "everything" are not offered. Allow rules in Claude's own settings files (the account's or the project's) still count for commands.
- Codex gets its read-only sandbox, Cursor `--mode ask`.
- The agent is told about the mode in the system prompt (Claude) or in front of the message, where it says that it is about that message only, since it stays in the session.

Claude's own plan mode is not used: it wants `ExitPlanMode`, which Cursor and Codex do not have. A plan is an ordinary reply with a heading `## Plan` (`plan_of`), so it is in the history and another account can carry it out. While it is changed in the message box, `Workbench::planning` is set; it is kept with the draft.

A run keeps the mode it started with (`RunSetup::mode`). A message sent into a reply that runs in another mode stops that reply (`run_outdated`), or it would be carried out with the wrong rights.

### Context and what a reply took
`workbench/context.rs`. The figures come from the CLIs' own output:

- `AgentEvent::Spent` is what one step of a reply used. For Claude that is the usage in `message_delta`, because the totals in `result` add up over the whole session; subagents are left out. Cursor reports it once, at the end. Codex's figure may cover the whole thread, so its replies show only the time.
- `AgentEvent::ContextSize` is how much the session holds and `ContextWindows` how much each model can hold (`modelUsage` in Claude's `result`, so it is known after the first reply). `window_of` picks the chat's own model, as the CLI also does small jobs on others. Without a window the meter shows tokens instead of a percentage; Cursor and Codex have no meter.

A reply's figures are stored with the message (`messages.ms`, `tokens_*`), the window with the session (`chat_sessions.context_window`).

"Summarize and continue" sends an ordinary message in Ask mode, with instructions the chat does not show. While it runs the chat is in `Workbench::summarizing`, and messages wait in the queue even with "send now", or they would end up in the summary. When the summary is there, the stored session is forgotten and a note (`DONE`) is added. The next message therefore starts a new session, and `to_carry_over` gives it only what comes from that summary on, for any account. If the summary fails or is stopped, the old session stays.

### A second opinion
`workbench/second_opinion.rs`. The opinion is a chat inside the main one (`create_sub_chat`, like a subagent's), with a run of its own on the other account in Ask mode. So the main chat, its session and its history are not touched, and both can work at the same time. `start_turn` gets the main chat's messages up to the judged reply as `prior`, so the account sees them as a transcript; `how_to_judge` adds the instructions, which the chat does not show. The chat works in the folder of the main chat, or of its attempt.

It is told from a subagent's chat by its first message (`is_opinion`) and cannot be written to either: its own history lacks the main chat, which a new session would need. Asking again starts another one. Questions about commands show in its bar. "Use in main chat" only fills the message box there. Deleting the main chat ends the run (`forget_subagents`).

### The suggested message
`workbench/next_idea.rs`, setting `suggest_next`. After a reply that ended well in the chat on screen, `claude::complete` asks Haiku on the account that replied, with the last message and the reply, both cut to a limit, and no tools or session. Only Claude accounts have such a small helper; a chat on another provider is never sent to a Claude account for this. The suggestion belongs to one reply (`Idea::after`) and is not stored. It is shown as the placeholder of the message box, which `show_idea` keeps up to date on every render, and Tab takes it (`take_idea`, after the list for `@` and `/`). If the request fails, the box looks as always.

### Queue and "send now"

Messages the agent has not got yet, queued or sent into the turn, are drawn at the end of the log (`ChatLog::pending_row`). Both are saved with the chat's draft.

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
only passed when `claude --help` lists it (`claude::probe`). A subagent is known by its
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
  places. Pictures come from its live video (`linux/feed.rs`): PipeWire, loaded while running, so the app also
  starts without it. Only the last picture is kept, in memory, and the video rests after 10 s without requests.
  It is asked for in the screen's exact pixels: KWin fits its picture into any other size, with borders, and clicks
  would miss. Without it, or when the size is off, pictures come from the Screenshot portal (the whole desktop, cut
  to the screen; the file it leaves in Pictures is deleted at once), which takes up to half a second. The system asks twice on first
  use: remote control (remembered with a token in `<data>/computer/`) and screenshots (remembered by the system).
- After an action the server waits until the screen is still (`still.rs`, tool `settle`, not listed for Claude):
  at least 0.3 s, then until nothing larger than a blinking cursor changed for 0.2 s, at most 2.5 s. After a press on which
  nothing happened yet it waits up to 1.1 s for something to start (`expect`): pages take that long to answer. A video that
  played already before the action is not waited for. Without live video it is a fixed time.
- X11 (`linux/x11.rs`), macOS and Windows (`native.rs`): `enigo` for input, the X server or `xcap` for
  pictures. macOS needs Accessibility and Screen Recording for Sennit.

## Voice

Voice (`voice` crate, `workbench/voice_view.rs`): the microphone button records until it is pressed again,
a speech model turns the sound into text on this computer, and the text goes into the
composer (`voice_send` sends it at once).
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
  it listens again only with `assistant_listen` on (off by default), never while it works.
- Quick way of working (`agents::pilot`, setting `assistant_quick`): one CLI is kept running (5 minutes after
  the last request) with its own short system prompt and no tools. It writes one command per line
  (`pilot/lines.rs`), and each is done the moment the line is complete, through the app's own
  `--computer-server` (`pilot/driver.rs`); after at most 8 it gets a new look at the screen. Looks are what takes long, so it is told
  to work ahead: `press`, `fill` and `until` wait up to 5 s for a name that is not there yet, and the step after `open`
  waits for the new window (keys would end up in the old one). Such steps have a name and no number; numbers and pixels only
  count on the picture the model saw (`View::unseen`). `instant.rs` does
  "scroll down", "new tab" or "open X" without a model. `agent "..."` hands the task to the full agent, which
  gets the conversation. For the rest of the app it is a `Run` like any other.
- What worked is done again without the model (`pilot/recall.rs`, setting `assistant_remember`): when the model writes
  `repeatable` before `done`, the steps are kept in `<data>/computer/steps.json` under the words of the request.
  Only steps by name, keys and typing are kept, each with the program it was meant for; a click at a pixel, a failed
  step or a question spoils it, and what sends, deletes or pays is never kept or repeated. Repeating checks the
  program and the name before each step and the title at the end. When something is different, the model goes on
  from there and is told what was done. An entry is taken out while it is used, so Stop or a failure forgets it, as
  does a "no" right after it.
- Buttons by name (`desktop::apps`, tool `look`): on Linux programs tell their buttons and fields over the
  accessibility bus (AT-SPI), and a KWin script tells where windows are and which is in front. Pressing works in
  covered windows and leaves the mouse alone. The name decides what is pressed, not the number. The bus is
  switched on only while the server runs; a program's first list grows bit by bit, so the first look waits until
  it is settled. Chromium and everything built on it (Chrome, Discord, VS Code) joins that bus only when somebody
  listens at the moment it starts, and then tells no more than its window until the attributes of that window are asked for
  (`Atspi::wake`). So `open` connects first; one that was already running stays blind until it is restarted. It also counts
  places from the edge of its shadow without saying so, which KWin's `bufferGeometry` makes up for. Games tell nothing:
  then it goes by the picture and uses the mouse. Windows and macOS have no such list yet.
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
passphrase, host key) happens in a real terminal pane. A script first prints a mark, and what comes
before it is dropped: a `.bashrc` that prints something must not end up in a file that is read.

### The AI on a server

`workbench/server_place.rs` decides where a chat works (`Works`). A chat of a project on a server never
works in a folder of this computer instead: while its server is not open, it is refused.

**Claude works on the server itself.** Its CLI runs here, with the account's login, in an empty folder
per project (`server-chats/`, by which its sessions are kept). Its own shell and file tools are off
(`--tools`, and `--disallowedTools` on top). In their place it gets ours, with the same names, as an MCP
server that talks through the CLI's stdin and stdout (`agents::server`); `server_host.rs` in `ui` carries
them out over the open SSH connection. Nothing is installed on the server and nobody signs in there.

- **Permissions** are decided by the app (`server/access.rs`), not by the CLI, whose rules do not work for
  tools it does not know. A call runs only if the user agreed to it or a rule covers it. What was allowed
  on this computer does not count on a server: rules for one are stored with its name before them
  (`me@box Bash(make:*)`). As root only rules for single commands count (`for_root`).
- **Commands** (`remote::exec`) are watched by the server: it ends them, with all their children, when our
  end closes or gives no sign of life for 30 s. We give up after 20 s without an answer. What a command
  leaves running on purpose (`nohup`) stays when it ends normally, not after Stop.
- **Files of this computer:** the CLI would read an `@/etc/hosts` in a message here and send it along, also
  with its file tools off, so `without_mentions` breaks these. Attached files are uploaded to
  `~/.cache/sennit/attachments`, images go along as pictures. Paths with `pane:` are the files of programs
  for the pane, the only ones here that the tools reach.
- The user's own MCP servers and skills still run on this computer; Claude is told so.
- `CLAUDE.md` files are read on the server and given as instructions.

**Cursor, Codex and the assistant on screen** have no such way in: the folder is mounted with `sshfs` and
the CLI runs here inside the mount (`remote_ai.rs`); agent paths are translated back to server paths. The
chat says "Local (sshfs)" then.

### Trash

Deleting in the tree, and undoing a file the agent created, moves it to a trash on the server
(`remote::trash`, panel in `workbench/remote_trash.rs`): the freedesktop.org layout, in the home
folder's trash, or in `.Trash-<uid>` at the top of the disk when that is another one. It is always a
rename, never a copy across disks. Where neither works the answer is `RemoteError::NoTrash`, and
the tree asks before it deletes for good. The panel lists what came from inside the open folder;
putting back never overwrites. What the agent itself deletes does not go through the trash.

## Extensions

A package is a folder with `extension.toml` (themes, snippets, commands, completions, hover,
definitions, an optional `.wasm`). `extensions::inspect_dir` runs all install checks; `install` copies only the
checked files and records a hash that is re-verified on every load. The runtime instantiates the
module fresh per call with fuel and memory limits; host functions are gated by permissions and
only *collect* effects (notify, insert, file writes) that the app applies itself.

Settings (`extensions::settings`, API 2) are declared in the manifest and edited on the
extension's card (`workbench/ext_settings.rs`). Only values that differ from the default are
stored, as JSON under `ext_settings:<id>` in the settings table; every load checks them against
the manifest and falls back to the default. The runtime holds the resulting values per
extension, so the host function `setting` cannot reach those of another one. It has no
permission: the module may import it only if the manifest declares settings.

Hover and definitions (`extensions::code_info`, API 2) are JSON questions like completions
(`Runtime::ask`), sent from a worker thread by `ExtSource` (`ext_info.rs`). `install_completions`
gives each editor its hooks, with or without a language server: a hover shows the server's text
and the extensions' below it, a definition comes from the extensions only when the server has
none. The runtime turns a target into a path itself: the document, or an existing file whose real
path is inside the open folder. Hover text is plain (`escape_markdown`), because a Markdown link
or picture could carry the user's code to a server.

Tab stops: `extensions::expand_snippet` parses a body into text and stops. The editor component
knows no snippets, so the list of suggestions notes the one it is about to insert and
`workbench/snippet_stops.rs` recognizes that edit. It then keeps
the ranges in place through every edit (`Stops::edit`) and catches Tab, Shift+Tab and Escape before
the editor does. An edit outside the current stop ends it.

Shortcuts live in the app's keymap (`keymap.rs`), next to the app's own and in the same saved
setting. `Keymap::ext_shortcuts` decides which are live: the app's commands first, then what the
user set for an extension, then the manifests' suggestions in order of installation
(`installed_at` in the install state). A suggestion also yields to the library's own bindings
and to a longer or shorter shortcut that starts the same way. What loses is not bound and shown
as a conflict. All of them run the action `RunExtCommand` and are off in the terminal. See
[EXTENSIONS.md](EXTENSIONS.md) and [SECURITY.md](../SECURITY.md).

## Panes

A program of the user's fills a column beside the whole main view (`beside_pane` in `workbench/panes/area.rs`), so it works in the
editor and the Agent view and leaves tabs and docking alone. The messages are JSON lines on stdin and stdout, some followed by raw
bytes; [PANES.md](PANES.md) describes them for authors. The `panes` crate runs the program and checks what it sends, `workbench/panes/` draws it.

- **Reading** (`io.rs`, `limits.rs`): sizes are checked before the bytes are read, pictures by their header before they are decoded. A
  message with wrong fields is answered with `error`; only when the start of the next one is unknown is the program stopped. Events
  go to the UI one at a time and pictures are converted on worker threads, so a program that is too fast has to wait.
- **Writing** (`process/queue.rs`): limited by bytes. From 64 KB on, mouse moves, scrolling and sizes are merged, never past another message.
- **The guard** (`guard.rs`): the app starts itself as `--pane-guard <its process id> <command>`, and that starts the program, which has the guard's
  stdin, stdout and stderr. On Windows the guard puts itself in a job object before it starts the program, so everything ends with the guard, and
  it waits for the app's process. Elsewhere it leads a process group and checks twice a second whether the app is still its parent; stop the **group**, never
  the guard alone. How the program ended comes back as a marked line on stderr. It is started from `current_exe()`, not from the AppImage file.
- **No internet** (`lock.rs`): the guard starts the program locked in. On Windows in the AppContainer `Sennit.Pane`, with one capability per
  folder it may use, derived from the path, and an entry for it in the folder's access list, so nothing has to be taken back when it ends. That list is
  only written the first time; for a large project this takes a moment. On Linux a seccomp filter, on macOS `sandbox-exec`. `folders.rs` in ui decides which folders.
  Windows 10 does not let such a program open `NUL`, which Git and Cargo need; the Python helper puts an empty file in its place.
- **Stopping:** `bye`, then 2 s. On quit all programs together get 150 ms (`end_all`), as gpui allows quit handlers only 200 ms; the guards end the rest.
- **What may start** (`card.rs`, `command.rs`): the list is the setting `pane_programs`, with the command the user agreed to (`Saved::approved`). The command is worked out
  again before every start and compared; another one brings the question back. Exactly the command that was shown is saved and started.
  `pane_open:<project>` remembers the last program of a project. Nothing is read from the project itself.
  Another window is another process, so the list is read from the database before every change and start, and one entry is changed in one transaction
  (`Db::update_setting`, `saved::change`). A command may not name a file that would be looked up in the open project. `Shown` decides what happens to the
  program on a project switch and on Restart.
- **Canvas** (`canvas.rs`): every `frame` gets one `drawn`, also when it was skipped or unusable. It is sent after the window was presented, and says
  `shown: false` for a frame of another size, although that is drawn. Its key context `PaneCanvas` gives up the same shortcuts as the terminal.
- **Changed code:** a program that says `outdated` is started again with the same command when no reply runs in the project (`reload_when_free`), or when
  Claude opens it. This does not depend on what Claude was told: a chat that is resumed keeps the instructions and tools it began with.
- **After input:** `offer`, `open_file`, `pick_folder` and `copy` work for 1 s after the user did something in the pane (`Panes::send` notes it).

**Tools for Claude** (`servers.rs`). The app is an MCP server on `127.0.0.1` for them (`panes/src/tools.rs`), with a random token per program and window, kept in memory while the
app runs and replaced when the command changes. It passes `tools/list` and `tools/call` to the program as messages, which has no network. `Case::gets_tools` decides who gets it: a Claude chat of the open local project, working in its folder, no attempt and
not the assistant, while the program that was started for this project is ready. Such a run gets a config file of its own with the user's MCP servers and
`pane-<name>`, written just before the CLI starts to `<data>/mcp/runs/<random>/<random>.json` (mode 0600 on Linux and macOS) and passed with `--mcp-config`. So the token is never on a
command line. The file is removed when the run ends and the folder when the app quits; a lock file in it tells the next start which folders were left by a crash.
Names that start with `pane-` are reserved. If a server with the pane's name exists anyway, also in a `.mcp.json` of the project or the folders above it or in the chat's own `--mcp-config`, the run goes without the tools and the chat
says so.

Permissions go by name, and any project can bring a server with the name of a pane. So every run starts without rules for `mcp__pane-*`
(`take_pane_rules`), and only one that really got the pane's server gets the rules for it back. Saved ones count only if the database still has them and
the program runs with the command in the list. The yes to a command saves the rule for all tools of that program (`allow_pane_tools`), and so does "Always allow" later; the question says so. "Always allow" is saved only when the question came from a run that had the pane's server; otherwise it holds
for that run alone. The rules are taken back in the database when the command changes or the program is removed (`forget_pane_permission`). Every window has
its own copy of the list of rules, so it is saved as changes to what is stored (`Settings::change_tools`), not as a whole.
`Panes::given` remembers the server each chat's last run got. The mark in the header (`tools_mark`) comes from it: a run kept alive for background work does not
get tools later, and is ended with a click there, so that the next message starts one that has them.

**Claude opens a program** (`by_claude.rs`, `agents/open_pane.rs`). A run in a chat for which programs work, and that can ask, gets a tool `open` of the server
`sennit-panes` and is told which programs are in the list. The server is the app itself: the CLI sends the MCP messages over its stdout (`"type": "sdk"` in the config, as
the Agent SDK does it), and the `agents` crate answers all but the call. Before the call the CLI asks for permission. The app then works out the command. If the user agreed to
exactly that one before, nothing else runs in the pane and Claude suggests no new folder, it says yes itself; otherwise the question is shown in the chat (`Wish`). Suggested folders
(`folders::suggested`) are shown as the real path, saved with the yes, and the program is started again to have them. The call starts the program and is
answered once it is ready and the CLI has its server, with a header that is new every time: the CLI keeps its connection to a server that looks the same, and
would not see the changed tools of a program that was started again (`mcp_set_servers`, which takes the whole list of such servers and so has to name `sennit-panes` again).

**What extensions bring** (`from_ext.rs`, `[panes]` in the manifest, API 3). `Found` holds the kit (texts for Claude and the folder of the Python
helper), finished programs, and what other extensions tell Claude. Without a kit, `Case::fits` is false for every chat: no tools, no server, no text. The
kit is the extension Panes in `pane-sdk`, whose files are compiled in and installed through the usual review (`review_built_in`). Programs of extensions
are put into the list each time it is read (`saved::add_found`), as `Source::Extension`, and stored with the first change. Those of an extension that is off stay stored
but are left out (`saved::usable`), so that the yes counts again later; removing the extension removes them. Before a start `extensions::runnable_now` checks the
files against their hash, and Python is told to leave no files there.

**Claude writes a program** (`made.rs`). The same server has `guide`, answered in the `agents` crate with the text of the kit (`PaneOffer`), and `create`. The question before
`create` is always shown. The name, the folder `<data>/pane-programs/<name>` and the command are worked out for it, but written only after the yes (`made::write`, never
into a folder that exists). The call that follows is matched to the answer by its whole input (`Openings::made`), so other code than the one shown finds nothing. Rules for
`Read` and `Edit` in that folder come with the yes and with later runs in the same project (`Saved::project`). When to use the pane is said in the system prompt
(`open_pane::guidance`, with the text of the kit) and again in the description of `create`: a resumed chat keeps its old system prompt, but gets new tools.

A call that came without the question, because a project's settings allow it, opens nothing (`Openings::agreed`). A program is not offered when Claude knows
another server of its name.

Debug builds start a program in the pane with `SENNIT_PANE="python demo.py"`, without asking.

## Platform notes

What works on Windows and macOS is in the table under Platforms in [GUIDE.md](GUIDE.md). Code that touches the OS is guarded with `cfg`
(Unix permissions and sockets, `/proc`, `fusermount`, symlinks) and has Windows/macOS
alternatives or a clear "unavailable". Remote paths are POSIX strings even on Windows: the
`remote` crate converts separators before a path reaches the server.
