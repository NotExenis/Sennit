# Sennit

<p align="center">
  <img src="docs/screenshots/editor-chat.png" alt="Sennit: the editor with the AI chat open next to the code, continuing one conversation across two accounts" width="900">
</p>

<p align="center">
  <b>One editor, all your AI subscriptions, one chat history.</b><br>
  No API keys: it runs the official CLIs you already pay for.
</p>

A fast, native code editor with a built-in AI chat, written in Rust. It does not talk to any
AI service itself: it drives the command-line tools you already have (`claude`, `cursor-agent`, `codex`)
as subprocesses, each signed in under your own account. That lets you keep **several
accounts** (for example two Claude subscriptions, a Cursor one and a ChatGPT one) and **one shared chat
history** across all of them, switching explicitly whenever you like.

> **Status: early.** Expect rough edges and breaking changes.
> - **Linux:** mostly tested. It is developed and used daily there.
> - **Windows:** builds and has a download, but is **untested**: it has not been run yet.
> - **macOS:** builds and has a download, but is **untested**: it has not been run yet.
>
> Details per feature are under [Platforms](#platforms).
> The app was called `claude-ide` up to 0.1.12. Installs that already have its data folder keep
> using it, so accounts stay signed in.

## See it in action

<p align="center">
  <img src="docs/screenshots/demo.gif" alt="Sennit starting up: opening a Rust file from the file tree, asking the chat a question on one account, then continuing the same chat on a second account" width="900">
</p>

## What it does

- **Editor**: tree-sitter highlighting for ~17 languages, tabs, find, file tree with a
  right-click menu, project search, command palette, integrated terminal (tabs, search,
  mouse support), an extensive settings page, and keyboard shortcuts you can change there.
  Language servers you have installed (rust-analyzer, clangd, pyright, typescript-language-server,
  gopls and others) give problems, completion, hover, go to definition, find references and
  rename. Also: split editor, Markdown preview, format document (rustfmt, prettier, ruff...),
  multiple cursors with Ctrl+D, go to line, toggle comment, and move, duplicate or delete lines.
  Tabs have a right-click menu (close others, to the right, saved, all) and Ctrl+Shift+T reopens
  the last closed one. Images open in a viewer tab, and Latin-1 (Windows-1252) and UTF-16 files
  open and are saved back in their own encoding. Search in files can match case, whole words or a
  regular expression, and skips what `.gitignore` lists. Each file keeps its own indentation
  (from `.editorconfig`, or as the file already has it). Unsaved edits come back after a crash.
  Start it with `sennit folder` or `sennit file:line`, or use "Open with".
- **Projects**: open or switch folders from the File menu or the folder name in the title bar
  (Ctrl+click a recent one for a new window; Ctrl+Shift+N opens an empty one). Each folder keeps
  its own open files and its own chats; chats from other folders are one click away in the list.
- **Start it like `claude`**: in a terminal, `sennit` opens the folder you are in, and takes
  Claude Code's options and a first message, for example
  `sennit --model sonnet --system-prompt-file review.md "review this branch"`. The options stay
  with that chat. `-c` continues the last chat in the folder, `-r` opens an earlier one, and
  `--account <name>` picks the account. Options that would skip the delete check
  (`--dangerously-skip-permissions`) or only make sense in a terminal (`-p`) are refused with a
  reason. See `sennit --help`. The packages and the Windows installer (a checkbox) put `sennit`
  on your PATH; for the AppImage or the Mac app use Settings -> About -> "Install the sennit
  command".
- **AI chat**: streaming replies, tool-call cards, diffs and one-click revert of what the
  agent changed, several chats at once in tabs (each with its own account, draft and running
  reply), chats you can rename, usage meters and a Usage page in Settings (with any Claude limit resets the account holds, used through the
  CLI's own `/limit-reset`), retry on another account, and an account switch that replays a
  condensed transcript so the new account has the context. Pick the model for each provider,
  and the effort level for Claude and OpenAI, right in the composer. Paste a screenshot or
  image into the chat and Claude or OpenAI sees it. Edit and resend an earlier message,
  regenerate the last reply, copy any code block, and type `@` to attach a project file.
  Messages written while a reply is running are queued, or sent right away with Ctrl+Enter.
  Claude's subagents each get a chat of their own, in a folder under the chat that started them,
  so you can follow any number of them live and keep talking to the main agent meanwhile.
  When you come back to a long Claude chat after an hour or more, it tells you how much would be
  read again and offers a fresh start from a summary.
  A command allow-list controls what
  the agent may run. MCP servers (command or HTTP) added in Settings are offered to Claude on
  every account.
- **An assistant on your screen**: press the robot in the left bar and a round button floats above all
  your programs until you close it or Sennit; it never appears by itself at startup. Press it and talk, or hold Ctrl+Alt+Space in any program while you talk. It does each step as
  soon as it thinks of it, shows with a pointer of its own where it works, and answers in a bubble. Ask it to show
  you how, and it points without clicking. It asks before it presses something that sends, deletes or
  pays. It only listens when you ask it to; a setting lets it listen again after each reply.
  Settings also has its place on the screen (top middle, left or right) and its Claude model. Stop, Escape in the bubble, or the same shortcut ends it at
  once; on macOS, Windows and X11 moving your mouse does too. You can also type. It asks for permission each time you start Sennit.
  `sennit --talk` does the same as the shortcut. On Linux it presses buttons by name in
  programs that support that, which leaves your mouse free; elsewhere it goes by pictures and uses your mouse. On GNOME (Wayland) it is an ordinary window, as GNOME lets no
  program float above others.
- **Claude can use your computer** (off by default): press the monitor button in a chat, and Claude
  can look at your screens, click and type in any program, for that chat only. A bar shows that it is on, with
  a Stop button. Linux (Wayland and X11), macOS and Windows; only tested on Linux with KDE so far.
- **Talk to it**: press the microphone, speak, press again. Speech is understood on your computer, by
  NVIDIA's Parakeet v3, which knows 25 European languages and finds out itself which one you speak. For
  Turkish, Chinese, Japanese and Korean, pick the language in Settings and it uses OpenAI's Whisper instead.
  In our small test in Dutch and English, Parakeet made about a third of the mistakes Whisper did and was
  3 to 4 times as fast. The model is downloaded once (415 MB, or 190 MB for Whisper), after asking you.
  Settings also has sending right away and reading replies aloud. Intel and AMD processors need AVX2.
  Only tested on Linux so far.
- **Attempts: one task, several accounts**: give the same task to, say, Claude and OpenAI at
  once. Each works in its own copy of your folder (a git worktree, made from the folder as it is,
  unsaved changes included), so they can't get in each other's way or touch your files. When an
  agent is done, Sennit runs your test command in its copy. A page shows each attempt's changed
  files, line counts and test result side by side; "Keep this one" applies that attempt to your
  folder and removes the copies. It says up front how many replies it will use, and you always
  pick the accounts yourself. Needs a local git folder.
- **Claude asks while it works**: when it wants to delete something, or anything else you have not allowed, it
  waits and shows you exactly what. Allow it, always allow it, or say no, and the same reply goes on. Deleting
  is asked every time, whatever else you allowed.
- **Agent view**: switch the window between Editor and Agent at the top, or with Ctrl+E. Agent puts your
  chats on the left (working, needs you, done), the open chat in the middle and the files it changed,
  with their diffs, on the right. Files, search and Source Control open there too; only opening a file
  goes to the editor. Both remember how you left them, and Sennit starts in the one you
  closed it in.
- **Proof view: which changes matter?** After an agent changed your code, Sennit can take out each
  change alone, in a hidden copy, and run your test command. **Proven** means a test fails
  without it, **build only** that it merely no longer compiles, **loose** that nothing notices, and
  **not read** that the check does not even look at that file. For a loose change you choose: let the agent write a
  test for it, take it out, or leave it. The checking uses no AI. Needs a local git folder and a test
  or build command; many changes in a slow project take a while.
- **Skills**: a built-in library of short, practical skills (languages, code review, tests,
  debugging...) installed into each account's own config, plus import from a folder or git.
- **Remote work over SSH**: browse and edit files on a server, search it, open a terminal in
  it, and let the AI work on remote folders (via `sshfs`). Uses your system `ssh`, keys and
  `~/.ssh/config`; the app never sees passwords or keys.
- **Extensions**: themes, snippets, code completion and commands, written by anyone as a
  folder (optionally with sandboxed WebAssembly code), checked before installing and limited to
  the permissions you approve. See [docs/EXTENSIONS.md](docs/EXTENSIONS.md).

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/accounts.png" alt="Accounts: two Claude accounts, a Cursor account and an OpenAI account, all signed in"></td>
    <td width="50%"><img src="docs/screenshots/skills.png" alt="Skills: bundled skills, enabled per account"></td>
  </tr>
  <tr>
    <td align="center"><b>Accounts</b>: each signs in through its own CLI</td>
    <td align="center"><b>Skills</b>: installed into every account</td>
  </tr>
</table>

## Privacy and safety

- The app makes **no network connections of its own** and has no telemetry. Only the CLIs you
  installed (and `ssh`/`git` when you use those features) touch the network. There are two exceptions: the
  **speech model**, downloaded once from huggingface.co if you say yes when you first use the microphone
  (a second one if you pick a language the first does not know) and checked against a built-in hash, and
  an **optional update check** (Settings, off by default): one anonymous request to GitHub for
  the latest *release*, through the system `curl`. It only tells you a newer version exists.
  A release is downloaded and installed only when you press "Check for updates" in Settings, and
  only if its signature and checksum verify.
- What you say is turned into text on your computer. Recordings stay in memory and are never saved or
  sent; only the text goes to the AI, like a typed message.
- It never reads, copies or transmits your login tokens: you sign in through each CLI's own
  flow, and each account lives in its own isolated config folder.
- Chat history is stored locally in a SQLite file in your user data folder (not encrypted).
- **Vendor terms:** there is no automatic account rotation. Switching accounts is always your
  own action; Sennit never changes accounts by itself, for example to get around usage limits.
  Each account still falls under its vendor's terms of use, and it is up to you to use them within
  those terms (some plans are meant for one person, for example).
- Extension code runs only in a WebAssembly sandbox: no network, no programs, files only inside
  the folder you have open and only if you approved it. See [SECURITY.md](SECURITY.md).

## Platforms

| | Linux | Windows | macOS |
|---|---|---|---|
| Editor, chat, terminal, skills, extensions | mostly tested (developed here) | builds; **untested** | builds; **untested** |
| Claude CLI | yes | yes (native installer) | yes |
| Cursor CLI | yes | **no** (Cursor ships no Windows CLI) | yes |
| OpenAI Codex CLI (ChatGPT sign-in) | yes (**not yet tried with a real account**) | OpenAI calls native Windows experimental | yes |
| SSH remote (files, search, terminal) | yes | yes, **key/agent logins only** (OpenSSH for Windows cannot share a connection) | yes |
| AI on remote folders (`sshfs`) | yes | no | needs macFUSE (untested) |

Windows and macOS are the next focus. If you try one, bug reports with details are very welcome.

## Install

The AI command-line tools are not included: install and sign in to `claude`, `cursor-agent` or
`codex` yourself. The package managers below carry releases from the next published version on.

| | Command |
|---|---|
| Arch Linux (AUR) | `yay -S sennit-bin` (or `paru -S sennit-bin`) |
| Arch Linux (pacman, no AUR helper) | `sudo pacman -U <url>`, with the url of the newest `.pkg.tar.zst` from [the package files](https://github.com/NotExenis/Sennit/releases/tag/packages) |
| Flatpak (Flathub) | `flatpak install flathub io.github.NotExenis.Sennit` (once accepted on Flathub) |
| Windows (winget) | `winget install NotExenis.Sennit` (once accepted in winget) |
| Windows (Scoop) | `scoop bucket add sennit https://github.com/NotExenis/Sennit` then `scoop install sennit` |

The Flatpak runs `claude`, `git`, `ssh` and your shell **on your system** (through
`flatpak-spawn --host`), so it uses your normal logins and keys. Package-manager installs are
updated through that package manager, not from inside the app.

Or download from the [Releases](https://github.com/NotExenis/Sennit/releases) page (verify the
file against `SHA256SUMS`; releases also carry GitHub build-provenance attestations):

- **Linux**: `sennit-<version>-x86_64.AppImage`. `chmod +x` it
  and run it. For the icon in your taskbar, run it once from the AppImage menu entry of your
  launcher or use `packaging/linux/install-desktop.sh`.
- **Windows** (**untested**, please report what breaks): `sennit-<version>-windows-x64-setup.exe`
  (installs for your user, no administrator rights). The builds are **not code-signed yet**, so
  Windows SmartScreen will warn ("unrecognized app"): choose *More info* -> *Run anyway*, or build from
  source.
- **macOS** (**untested**, please report what breaks; macOS 11 or newer, Apple Silicon and Intel):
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
(replaced in place, then "Restart now") and on Windows (runs the verified installer). Other installs
get a link to the release page. After an update, Sennit shows the bigger changes once; Settings -> About
shows them again. They are part of the app, so nothing is fetched for it. Details and the maintainer setup: [docs/RELEASING.md](docs/RELEASING.md).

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
`ssh`, and `sshfs` (AI on remote folders; Linux/macOS). For speech on Linux: `pw-record`, `parecord` or
`arecord` (microphone), and `espeak-ng` (reading replies aloud).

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
  voice/       microphone, speech recognition, reading aloud
  lsp/         language server client
  extensions/  extension packages, install-time checks, WebAssembly sandbox
extensions-sdk/   SDK and example for writing extensions
docs/             architecture, roadmap, extension guide
```

More in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Contributing: [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) at your option.
Third-party notices are in [NOTICE](NOTICE). Not affiliated with Anthropic, Cursor or OpenAI.
