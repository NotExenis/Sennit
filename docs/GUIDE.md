# Sennit guide

Everything Sennit does, in detail. New here? Start with the [README](../README.md).

- [Features](#features)
- [Privacy and safety](#privacy-and-safety)
- [Platforms](#platforms)
- [Install](#install) and [updates](#updates)
- [Build and run](#build-and-run)
- [Layout of the code](#layout)

## Features

### Editor

Tree-sitter highlighting for ~20 languages, tabs, find, file tree with a
right-click menu, project search, command palette, integrated terminal (tabs, up to six
side by side with the split button or by dragging a tab onto the terminal, search, mouse support, paste with Ctrl+V, or another key you choose in Settings > Keyboard, copy with Ctrl+Shift+C; on macOS Cmd+V and Cmd+C. Ctrl+Shift+V and Shift+Insert always paste too), an extensive settings page, and keyboard shortcuts you can change there.
Language servers (rust-analyzer, clangd, pyright, typescript-language-server,
gopls, intelephense or phpactor for PHP, and others) give problems, completion, hover, go to definition, find references, rename,
quick fixes (Ctrl+.), parameter hints while you type a call, an outline of the file (Ctrl+Shift+O)
and a search for any function or type in the project (Ctrl+T). Install them on the Extensions page, or click the server's name
in the status bar; one that is on your `PATH` already works by itself. The list of suggestions shows the description of the selected
one next to it (scroll it with the mouse wheel). It also offers whole blocks, such as a function, class or loop, in Rust, Python, JavaScript,
TypeScript, Go, C, C++, Java, C#, PHP and shell scripts, with or without a language server: type `def`, `fn` or `for`, press Enter, and use Tab to go from one place to fill in
to the next. These are fixed templates and cost no tokens. Also: split editor (Ctrl+\: the file shows in both halves, each with its own cursor and scroll position; click another tab for another file on the left), Markdown preview, format document (rustfmt, prettier, ruff, Pint or Mago for PHP...),
multiple cursors with Ctrl+D, go to line, toggle comment, and move, duplicate or delete lines.
Early support for [Rattle](https://github.com/anthropics/rattle), Anthropic's verified language: `.rt` files and
their AnTT proofs (`.antt`) are highlighted, and with `antt` on your `PATH` its language server shows problems,
types and definitions in the proofs. There is no language server for `.rt` files yet, and no formatting for either.
[Blood](https://github.com/anomalyco/blood) files (`.blood`) are highlighted too. With Blood installed (`blood` on your `PATH`), its
language server shows problems and the outline, and hover and definitions as long as the file has no errors. Blood itself has no
completion, rename or formatting yet.
Ctrl+N (or a double-click on the empty part of the tab bar) starts an untitled file, which asks
where to go when you save it; Ctrl+Shift+S saves any file under another name, also in a folder on
a server, and asks before it replaces a file. Quitting warns about untitled files with text in them.
Tabs have a right-click menu (close others, to the right, saved, all) and Ctrl+Shift+T reopens
the last closed one. Images open in a viewer tab, and Latin-1 (Windows-1252) and UTF-16 files
open and are saved back in their own encoding. Search in files can match case, whole words or a
regular expression, and skips what `.gitignore` lists. Each file keeps its own indentation
(from `.editorconfig`, or as the file already has it). Unsaved edits come back after a crash.
Start it with `sennit folder` or `sennit file:line`, or use "Open with".

### Source Control

Stage files or single parts, commit, pull and push, branches, merges, stashes,
remotes, tags and history. Rebase a branch and resolve its conflicts in the panel, or abort. A force
push first shows what it would replace, and stops if the remote changed in the meantime.

Git blame shows in the status bar who last changed the line you are on, when, and in which commit;
click it to see that commit. It is off at first: run "Git blame on or off" from the command palette
or switch it on in Settings > Editor. It follows unsaved edits, and works for files on this computer only.

### Projects

Open or switch folders from the File menu or the folder name in the title bar
(Ctrl+click a recent one for a new window; Ctrl+Shift+N opens an empty one). Each folder keeps
its own open files and its own chats; chats from other folders are one click away in the list.

### Start it like `claude`

In a terminal, `sennit` opens the folder you are in, and takes
Claude Code's options and a first message, for example
`sennit --model sonnet --system-prompt-file review.md "review this branch"`. The options stay
with that chat. `-c` continues the last chat in the folder, `-r` opens an earlier one, and
`--account <name>` picks the account. Options that would skip the delete check
(`--dangerously-skip-permissions`) or only make sense in a terminal (`-p`) are refused with a
reason. See `sennit --help`. The packages and the Windows installer (a checkbox) put `sennit`
on your PATH; for the AppImage or the Mac app use Settings -> About -> "Install the sennit
command".

### AI chat

Streaming replies, tool-call cards, diffs and one-click revert of what the
agent changed (in a git folder also what it changed with shell commands), several chats at once in tabs (each with its own account, draft and running
reply), chats you can rename, usage meters and a Usage page in Settings (for Claude and OpenAI accounts; with any Claude limit resets the account holds, used through the
CLI's own `/limit-reset`), retry on another account, and an account switch that replays a
condensed transcript so the new account has the context. Pick the model for each provider,
and the effort level for Claude and OpenAI, right in the composer. Paste a screenshot or
image into the chat and Claude or OpenAI sees it. Copy any code block.
Edit and resend an earlier message or regenerate the last reply: the old version stays, and `‹ 2/3 ›`
switches between them. The branch button on a message starts a new chat from there. The round arrow
puts files back to how they were before a message, or after a reply. It first shows what would change,
leaves files you changed yourself unticked, and can be undone. Switching versions does not touch your files.
Type `@` to add things to your message: files, folders, functions and types by name, the open file,
the selected code, problems, uncommitted git changes, terminal output, or files from anywhere. Type `/`
for skills and saved prompts. Both lists work with the arrow keys and Enter. The bookmark button saves
a message to use again, the arrows button makes the box bigger, and the Up key in an empty box brings
back earlier messages.
In the editor, Ctrl+L sends the selected code to the chat, and "Fix with AI" (right click, or the quick
fix menu) writes a message about the problem at the cursor for you to send.
What the agent says between its steps is gray with a line beside it; the answer itself is normal text.
While a reply runs you see the current step, how long it takes and the agent's to-do list (Claude).
Click a tool call to see the whole command and its output, or the diff, with buttons to copy it or run the
command again in a terminal. Several calls in a row, and the agent's thinking, fold into one line. It
still opens after a restart. Settings > Chat and agent can turn the to-do list and keeping the output off.
"Show code changes in the chat" there (off by default) shows the first changed lines of every file the agent
edits, in color. Click the code to see the whole change, or the file name to open the file. Changes made by a
command, and edits by the OpenAI agent to files that existed already, still show as one line.
Click a path in a reply, like `src/main.rs:42`, to open it there. A code block can be applied to its file
(you see the change first), inserted at the cursor, put in a new file, or run in a terminal if it is a
command. Select text in the chat to quote it or have it explained. After a reply that changed files
there are buttons to run the tests, review the changes and commit; after a stopped one, to continue.
What you were still writing stays with its chat, also after closing its tab or the app.
Messages written while a reply is running are queued, or sent right away with Ctrl+Enter. Until the agent
has them they are at the end of the chat with a dashed border; a queued one can be sent now, edited or removed there.
Search in the open chat with Ctrl+F (or the magnifying glass above it): Enter goes to older places, Shift+Enter
to newer ones. A chat opened while you search the chat list opens right at what you searched for.
Alt+PageUp and Alt+PageDown go to your previous and next message. When you have scrolled up, small buttons do the
same, and one takes you to the end; it says "New messages" when something came in.
Right-click a chat in the list to pin it to the top, give it tags or archive it. Press a tag below the search
box, or type `#tag`, to see only those chats. Archived chats are behind a button below the list, turn up when you
search, and come back when you write in them. The bookmark button on a message marks it; Ctrl+Shift+B (or the
bookmark above the chat list) lists the bookmarks of all chats and takes you there.

The first button below the message box (or Ctrl+Shift+E) says what the agent may do in this chat:

- **Ask** only reads and answers.
- **Plan** looks into it and writes a plan, without changing anything. "Run plan" carries it out; "Edit plan" puts
  it in the message box so you can change it first. Both switch the chat to Edit.
- **Edit** changes files and runs commands, as your permission settings allow.

In Ask and Plan, files cannot be edited, and Claude asks you before any command that does more than read. If you
switch while a reply runs, that reply goes on as it started; the next message uses the new mode. Settings has
"New chats start in".

**What a reply takes.** Next to the name above a reply you see how long it took and, for Claude and Cursor, how many
tokens it wrote. Point at it for what it read. Work by subagents is not counted. "Show what a reply took" in Settings
switches it off.

**How full the agent's memory is.** "Context 23%" under the message box says how much of the chat a Claude agent has in
mind; every message makes it read all of that again. From 80% it stands out. Click it for "Summarize and continue in
a fresh session" (also in All commands, for every account): the agent writes a summary, and your next message starts a new session that knows
only that summary. The chat itself stays whole. What you write in the meantime waits for the new session, and if you
stop the summary, everything stays as it was.

**A second opinion.** The button with two people on a reply asks another of your accounts what it thinks of that reply. You
pick the account, and it uses that account's limits. It gets the chat up to there, may read your files but not change them, and
answers in a chat of its own below this one in the list. "Use in main chat" puts its answer in your message box, so you can add
to it before you send it. Also in All commands, for the last reply.

**A suggested message.** With "Suggest what to write next" on in Settings (it is off by default), the empty message box shows
a next message in grey after a reply. Tab takes it, so you can change it or press Enter to send it; just start typing to
ignore it. This works in chats on a Claude account and costs that account one more small request per reply, to its Haiku model.

The chat also works without a mouse. Every shortcut can be changed in Settings:

- **Ctrl+J** reads the chat: Up and Down go from message to message, Enter lists everything you can do with the
  one in hand (its files and code blocks too), Escape goes back to writing. Single keys do the common things:
  C copy, Q quote, E edit, R regenerate, B bookmark, N new chat from here, S second opinion, F put files back, O open tool calls,
  Left and Right other versions.
- **Ctrl+Shift+J** goes to another chat by name or tag.
- **Ctrl+Shift+H** searches all chats. The arrow keys pick one, Enter opens it at what you searched for; Ctrl+J
  then starts at that message.
- **Ctrl+Shift+A** answers the agent: allow or refuse, or pick from its options. When it wants to delete
  something, the list starts at "No".
- The command list (Ctrl+Shift+P) has the rest: stop the reply, choose the account, model or effort, open or
  revert the files the agent changed, and "This chat" for its pin, tags, archive, name and waiting messages.
Replies show when they were written, your own messages when you point at them, and a line marks each new day.
Settings > Chat and agent can turn that off.
The chat follows a reply as it grows. Scroll up and it stays where you are; scroll to the end to follow again.
If the app crashes during a reply, what was written so far is back in the chat at the next start.
When Claude has a question, you click an answer, or type your own, and the same reply goes on.
A system notification tells you when a chat is done or waits for you while you are in another
window (Settings can add a sound, or turn it off).
Claude's subagents each get a chat of their own, in a folder under the chat that started them,
so you can follow any number of them live and keep talking to the main agent meanwhile.
When you come back to a long Claude chat after an hour or more, it tells you how much would be
read again and offers a fresh start from a summary.
Give each account a color of its own by clicking its circle on the Accounts page. It then shows
on that account's replies, its chat tabs, the account picker, the usage overview and the status bar.
Settings > Chat and agent has the message style (your messages in bubbles, all of them, or none) and
how wide the conversation gets in the Agent view.
A command allow-list controls what
the agent may run. MCP servers (command or HTTP) added in Settings are offered to Claude on
every account.

### An assistant on your screen

Press the robot in the left bar and a round button floats above all
your programs until you close it or Sennit; it never appears by itself at startup. Press it and talk, or hold Ctrl+Alt+Space in any program while you talk. It does each step as
soon as it thinks of it, works ahead while a page or program is still opening, shows with a pointer of its own where it works, and answers in a bubble. Ask it to show
you how, and it points without clicking. It asks before it presses something that sends, deletes or
pays. Ask for the same thing in the same words again, and it repeats the steps that worked
at once, without Claude; if the screen looks different, Claude takes over (a setting switches this off and forgets
the steps). It only listens when you ask it to; a setting lets it listen again after each reply.
Settings also has its place on the screen (top middle, left or right) and its Claude model. Stop, Escape in the bubble, or the same shortcut ends it at
once; on macOS, Windows and X11 moving your mouse does too. You can also type. It asks for permission each time you start Sennit.
`sennit --talk` does the same as the shortcut. On Linux it presses buttons by name in
programs that support that, which leaves your mouse free; elsewhere it goes by pictures and uses your mouse. Chrome,
Discord, VS Code and the like only join in when they were started while the assistant was at work: let it open them, or
restart them once. On GNOME (Wayland) it is an ordinary window, as GNOME lets no
program float above others.

### Claude can use your computer

Off by default. Press the monitor button in a chat, and Claude
can look at your screens, click and type in any program, for that chat only. A bar shows that it is on, with
a Stop button. Linux (Wayland and X11), macOS and Windows; only tested on Linux with KDE so far.

### Talk to it

Press the microphone, speak, press again. Speech is understood on your computer, by
NVIDIA's Parakeet v3, which knows 25 European languages and finds out itself which one you speak. For
Turkish, Chinese, Japanese and Korean, pick the language in Settings and it uses OpenAI's Whisper instead.
In our small test in Dutch and English, Parakeet made about a third of the mistakes Whisper did and was
3 to 4 times as fast. The model is downloaded once (415 MB, or 190 MB for Whisper), after asking you.
Settings also has sending right away. Replies are text; Sennit does not read them aloud. Intel and AMD processors need AVX2.
Only tested on Linux so far.

### Attempts: one task, several accounts

Give the same task to, say, Claude and OpenAI at
once. Each works in its own copy of your folder (a git worktree, made from the folder as it is,
unsaved changes included), so they can't get in each other's way or touch your files. When an
agent is done, Sennit runs your test command in its copy. A page shows each attempt's changed
files, line counts and test result side by side; "Keep this one" applies that attempt to your
folder and removes the copies. It says up front how many replies it will use, and you always
pick the accounts yourself. When several pass, "Proof view" on an attempt shows how many of its changes the
tests really notice. Needs a local git folder.

### Claude asks while it works

When it wants to delete something, or anything else you have not allowed, it
waits and shows you exactly what. Allow it, always allow it, or say no, and the same reply goes on. Deleting
is asked every time, whatever else you allowed.

### Agent view

Switch the window between Editor and Agent at the top, or with Ctrl+E. Agent puts your
chats on the left (working, needs you, done), the open chat in the middle and the files it changed,
with their diffs, on the right. Files, search and Source Control open there too; only opening a file
goes to the editor. Both remember how you left them, and Sennit starts in the one you
closed it in.

### Proof view: which changes matter?

After an agent changed your code, Sennit can take out each
change alone, in a hidden copy, and run your test command. **Proven** means a test fails
without it, **build only** that it merely no longer compiles, **loose** that nothing notices, and
**not read** that the check does not even look at that file. For a loose change you choose: let the agent write a
test for it, take it out, or leave it. A new file is judged function by function. When you edit
the code afterwards the marks turn grey, and Sennit says which file changed, until you check again. The checking uses no AI. Needs a local git folder and a test
or build command; many changes in a slow project take a while.

### Skills

A built-in library of short, practical skills (languages, code review, tests,
debugging...) installed into each account's own config, plus import from a folder or git.

### Remote work over SSH

Browse and edit files on a server, search it, open a terminal in
it, and let the AI work there. Deleted files go to a trash
on the server and can be put back. Uses your system `ssh`, keys and `~/.ssh/config`; the app
never sees passwords or keys.

**Claude works on the server itself.** Open a folder on a server and the chat says `SSH: you@server`: its
commands run there and it reads and changes the files there, as if you typed them in the terminal. You
install nothing on the server and do not sign in to Claude there; your login stays on this PC.

- It asks before it runs something, and says on which server. "Always allow" and "Allow everything" count
  for that one server, not for your PC or other servers (Settings lists them with the server's name).
- Signed in as **root**, the chat says so in red. Then it asks before each change, and "Allow everything" lasts
  for one reply only.
- **Stop** ends the command on the server too. If the connection is lost, the server ends it within half a
  minute, nothing runs on your PC instead, and the chat has a **Reconnect** button.
- A chat of a server only goes on while that server is open. **Open folder** in the chat brings it back.
- Files you attach from your PC are copied to `~/.cache/sennit/attachments` on the server and stay there.
- Web access, your MCP servers and programs for the pane still run on your PC.

Cursor, OpenAI and the assistant on screen cannot do this. They run on your PC, in a mount of the server's
folder (needs `sshfs`), and so do their commands: the chat says `Local (sshfs)`.

### Your own look

Settings > Appearance has ten themes to choose from: Sennit Dark, Midnight, Graphite, Black, Forest, Ember and Plum,
and the light ones Light, Sand and Mist. Each colors the whole app, code and terminal included. The colors of code can also be chosen apart from it: Classic, Vivid, Pastel, Calm, Warm, Cool, Berry or Gray
go with any theme and adjust to its background. You can also pick every color yourself (window, side bar, code,
terminal...; your own colors stay on top of the theme), put a picture behind the whole window (GIF and animated WebP files move, unless you switch
"Play animation" off), and choose the fonts. Changes show at once, each
color has a reset arrow, and "Reset all colors and the background" in the command palette brings the default theme back.

- **Light and dark:** "Follow the system's light and dark mode" switches between two themes of your choice together with your desktop.
- **Picture:** with a background picture, the accent colors that go with it are one click away.
- **Shapes:** round, slightly round or square corners; compact or roomy lists; colored file icons; line spacing and
  ligatures of code (Settings > Editor) and the line spacing of the terminal (Settings > Terminal).
- **Your looks:** save all of it under a name, switch between looks, and export one to a file (the picture is in it) to import on another
  computer. "Back to how it was" undoes the last switch.
- **One project:** give a project its own theme or accent color, to tell its window from the others.

### Your own layout

- **Zen mode** (F11, or "Toggle Zen mode" in the command palette) leaves only the code, or only the chat in the Agent view, on the
  whole screen. The same key brings everything back as it was; opening a panel does too.
- **Left bar:** drag its buttons into your own order, also between the top and the bottom. Right-click it to hide buttons, show names below or beside
  the icons, make it smaller or larger, put it on the right, or hide it completely ("Show or hide the left bar" in the command palette brings it back;
  you can give that a shortcut). Counts show how many files changed and how many chats have a new reply or wait for your OK; they can be switched off.
  "Back to the original bar" undoes everything. All of it is also in Settings > General.
- **Status bar:** right-click it to show or hide items.

### Extensions

The Extensions page lists language servers to install (rust-analyzer, TypeScript, Pyright, clangd, gopls, HTML/CSS/JSON,
Intelephense, Bash, YAML, Taplo and Marksman), with a search box. The list comes with Sennit, so looking at it connects to nothing. Install puts
a server in Sennit's own folder, where Remove deletes it again; new versions come with Sennit's updates and wait for you to
press Update. Some need Node.js or Go. If a server fails, its card says why.

Themes, snippets with tab stops, code completion, hover text, go to definition
and commands (with their own settings and shortcuts, which never take one you already use),
written by anyone as a folder (optionally with sandboxed WebAssembly code), checked before installing and limited to
the permissions you approve. See [docs/EXTENSIONS.md](EXTENSIONS.md).

### Panes: your own programs in the window

A program of yours can fill a column to the right of the editor or the Agent view: a chart to point at, a
table, a small tutor, anything it draws. Claude can get its tools too, so you both work on the same thing.

- **Let Claude use it:** install **Panes** on the Extensions page. It comes with the app and needs Python (charts need matplotlib). Claude
  then opens your programs when they fit and writes small ones for the task at hand. Switch it off and Claude no longer knows about the pane.
- **Extensions with programs:** other extensions can bring finished programs, and need Panes. They are in the list under Settings > Panes.

- **Add one:** Settings > Panes > "Add from folder" for a program that comes with a `pane.toml`, or "Add by hand"
  with a title and a command. You see the exact command before it is saved, and are asked again when the command
  in the `pane.toml` changed. In a command typed by hand, write the full path of a script: the program works in the open project, so
  `tutor.py` alone would be that project's file, and is refused.
- **Open and close:** the frame button in the title bar, or "Show or hide the program pane" in the command palette (you can give it a
  shortcut in Settings). Hiding does not stop the program; the square button does, and the arrow next to it starts it again.
  In a window narrower than 1000 pixels the pane takes the place of the main view until you go back.
- **Change program or see its log:** click the title of the pane. It shows one program at a time.
- **Per project:** a program works for the open project and stops when you open another one. Each project remembers which program
  you used last. "Start with project" in Settings starts it when you open the project; otherwise it starts when you open the pane.
  In a project on a server no program starts.
- **Add to message:** a program can offer a text and a picture for the chat, for example the spot you clicked in a chart. It goes into your
  message only when you press that button, and you still send it yourself.
- **Tools for Claude:** chats with Claude in the open project get the tools of the running program, and Claude asks before it uses them. A
  reply that is already under way does not get them. The small robot at the top of the pane says that Claude has them in this chat, the
  loose plug that it does not. If Claude only waits for background work, click the plug to end that; your next message has the tools. Attempts, the assistant on screen, Cursor and OpenAI do not have them.
- **Keyboard:** when a program that draws its own pane has the keyboard, Shift+Escape gives it back.

- **No internet:** a pane program cannot use the network; Claude still can, and hands it what it needs. On Windows it can also only read its own
  folder, the open project and folders you pick for it (**Choose folder** in the pane, or **Allow** when Claude suggests one in the chat; Settings > Panes shows them). On Linux and macOS it can read and
  change your files, so add only what you trust.

Not available in the Flatpak version. Used in the real app on Windows only so far. To write one, see [PANES.md](PANES.md).

## Privacy and safety

- The app makes **no network connections of its own** and has no telemetry. Only the CLIs you
  installed (and `ssh`/`git` when you use those features) touch the network. There are three exceptions: the
  **speech model**, downloaded once from huggingface.co if you say yes when you first use the microphone
  (a second one if you pick a language the first does not know) and checked against a built-in hash;
  a **language server**, when you press Install on its card on the Extensions page (from github.com, or through your own
  npm or Go; the list itself is part of the app); and an **optional update check** (Settings, off by default): one anonymous request to GitHub for
  the latest *release*, through the system `curl`. It only tells you a newer version exists.
  A release is downloaded and installed only when you press "Check for updates" in Settings, and
  only if its signature and checksum verify.
- What you say is turned into text on your computer. Recordings stay in memory and are never saved or
  sent; only the text goes to the AI, like a typed message.
- It never reads, copies or transmits your login tokens: you sign in through each CLI's own
  flow, and each account lives in its own isolated config folder.
- Chat history is stored locally in a SQLite file in your user data folder (not encrypted). That includes
  what tool calls printed, up to 200 MB in total, after which the oldest goes first. Turn off "Keep what
  tools returned" in Settings if you do not want that. Longer text you add with `@`, like terminal
  output, is kept as a file there too, for about 30 days. What files held before and after each reply is
  kept as well, up to 200 MB; the setting is "Keep earlier versions of files".
- **Vendor terms:** there is no automatic account rotation. Switching accounts is always your
  own action; Sennit never changes accounts by itself, for example to get around usage limits.
  Each account still falls under its vendor's terms of use, and it is up to you to use them within
  those terms (some plans are meant for one person, for example).
- The module of an extension runs only in a WebAssembly sandbox: no network, no programs, files only inside
  the folder you have open and only if you approved it. See [SECURITY.md](../SECURITY.md).
- Programs for the pane, yours or of an extension, have no internet. Sennit starts one only after you saw its command. On Linux and macOS they can otherwise do what you can.

## Platforms

| | Linux | Windows | macOS |
|---|---|---|---|
| Editor, chat, terminal, skills, extensions | used every day (developed here) | yes, less used | yes, less used |
| Claude CLI | yes | yes (native installer) | yes |
| Cursor CLI | yes | **no** (Cursor ships no Windows CLI) | yes |
| OpenAI Codex CLI (ChatGPT sign-in) | yes | OpenAI calls native Windows experimental | yes |
| Panes (your own programs) | yes (tried by hand) | yes (tried by hand) | tests pass; **not yet used by hand** |
| SSH remote (files, search, terminal) | yes | yes, **key/agent logins only** (OpenSSH for Windows cannot share a connection) | yes |
| Claude on a server (SSH) | yes (tried by hand) | should work, untested | should work, untested |
| Cursor and OpenAI on remote folders (`sshfs`) | yes | no | needs macFUSE (untested) |

Sennit is developed on Linux. If you use it on Windows or macOS, bug reports with details are very welcome.

## Install

The AI command-line tools are not included: install and sign in to `claude`, `cursor-agent` or
`codex` yourself.

| | Command |
|---|---|
| Arch Linux (pacman) | `sudo pacman -U <url>`, with the url of the newest `.pkg.tar.zst` from [the package files](https://github.com/NotExenis/Sennit/releases/tag/packages) |
| Windows (Scoop) | `scoop bucket add sennit https://github.com/NotExenis/Sennit` then `scoop install sennit` |

A package for winget is prepared but not available yet.

The Flatpak runs `claude`, `git`, `ssh` and your shell **on your system** (through
`flatpak-spawn --host`), so it uses your normal logins and keys. Package-manager installs are
updated through that package manager, not from inside the app.

Or download from the [Releases](https://github.com/NotExenis/Sennit/releases) page (verify the
file against `SHA256SUMS`; releases also carry GitHub build-provenance attestations):

- **Linux**: `sennit-<version>-x86_64.AppImage`. `chmod +x` it
  and run it. For the icon in your taskbar, run it once from the AppImage menu entry of your
  launcher or use `packaging/linux/install-desktop.sh`.
- **Windows**: `sennit-<version>-windows-x64-setup.exe`
  (installs for your user, no administrator rights). The builds are **not code-signed yet**, so
  Windows SmartScreen will warn ("unrecognized app"): choose *More info* -> *Run anyway*, or build from
  source.
- **macOS** (macOS 11 or newer, Apple Silicon and Intel):
  `sennit-<version>-macos-universal.dmg`. Open it and drag Sennit to Applications. The app is
  **not signed with an Apple Developer ID or notarized yet**, so macOS blocks the first launch: open it
  once, then choose *System Settings -> Privacy & Security -> Open Anyway*.

### Updates

Updates are **never automatic**, and the app never follows a branch or commit. Releases are tagged
and published by the maintainers; you choose when to install one. Settings -> About has a
"Check for updates" button, and Settings -> General can check once at startup (off by default).
Checking only reports that a newer release exists.

If one exists, **Update now** downloads it, but installs it only if the release's `SHA256SUMS` carry
a valid signature from the project's release key (built into the app) and the download matches its
checksum; otherwise it is discarded and your installed copy is untouched. It works for the AppImage
(replaced in place, then "Restart now"), on Windows (runs the verified installer) and on macOS (the app is swapped
and restarted; move it to Applications first). Other installs
get a link to the release page. After an update, Sennit shows the bigger changes once; Settings -> About
shows them again. They are part of the app, so nothing is fetched for it. Details and the maintainer setup: [docs/RELEASING.md](RELEASING.md).

## Build and run

You need [rustup](https://rustup.rs). The repository pins a nightly toolchain in
`rust-toolchain.toml` (gpui needs nightly); rustup installs it on first use.

```sh
cargo run -p ui                      # debug build
cargo build --release -p ui          # optimized, ~58 MB
cargo test --workspace
```

**Linux**: a Vulkan-capable GPU and driver, and the usual build packages, e.g. on
Debian/Ubuntu: `build-essential cmake pkg-config clang libxkbcommon-dev libxkbcommon-x11-dev
libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig1-dev libvulkan-dev`. Wayland or X11.

**Windows**: Visual Studio Build Tools (MSVC) with the Windows SDK, CMake, and Git for Windows.
Optional: the OpenSSH client (Windows feature) for remote work.

**macOS**: Xcode command line tools (Metal is used for rendering) and CMake.

Optional runtime tools: the `claude` CLI, `cursor-agent`, `codex` (`npm install -g @openai/codex`), `git` (skill and extension import),
`ssh`, and `sshfs` (Cursor and OpenAI on remote folders; Linux/macOS). For speech on Linux: `pw-record`, `parecord` or
`arecord` (microphone).

## Layout

```
crates/
  ui/          the application (gpui)
  agents/      Claude, Cursor and Codex CLI adapters, provider-neutral event stream
  store/       SQLite: accounts, chats, settings
  skills/      skill parsing, bundled skills, import, per-account sync
  terminal/    shell in a PTY + VT emulation
  remote/      SSH hosts, remote file operations, sshfs mounts
  desktop/     screen, mouse and keyboard control for the agent
  voice/       microphone, speech recognition
  lsp/         language server client
  extensions/  extension packages, install-time checks, WebAssembly sandbox
  panes/       the user's programs in the pane: starting, ending, messages
extensions-sdk/   SDK and example for writing extensions
pane-sdk/         the extension Panes: what Claude is told, and the Python helper
docs/             architecture, roadmap, guides for extensions and panes
```

More in [docs/ARCHITECTURE.md](ARCHITECTURE.md). Contributing: [CONTRIBUTING.md](../CONTRIBUTING.md).
