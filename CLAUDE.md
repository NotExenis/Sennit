# CLAUDE.md

Guidance for AI coding assistants (and humans) working in this repository.

## Project

**Sennit** is a lightweight, clean-looking, native Rust code editor (VS Code-like) with a built-in AI chat panel. It lets you register **multiple paid accounts** (several Claude subscriptions, a Cursor subscription, OpenAI), pick which one to use per chat, and keep **one shared chat history** across all of them.

Core constraint: **no API keys and no direct calls to vendor HTTP APIs.** All AI access goes through the vendors' official CLIs run as subprocesses, each with its own isolated config/auth directory per account.

The app was called `claude-ide` up to 0.1.12. The old name stays only where existing installs need it (data folder, signing namespace, clean-up in the Windows installer); do not use it for anything new.

## Session workflow

1. If a local `HANDOFF.md` exists, read it first: private, untracked notes with the working agreement, current state and gotchas. Git worktrees do not have it; look in the main checkout. Where it differs from this section (for example on when to commit), it wins.
2. Read the section of `docs/ARCHITECTURE.md` for the part you will change, not the whole file.
3. Keep to the task; ask before expanding scope or changing a "decided" item below.
4. Before finishing, run fmt, clippy and the tests (see Commands), and update the docs your change touches (see Where things go).
5. Do not commit unless asked. Never bump the version, tag or release unless asked.
6. Commit messages: a plain sentence saying what changes for the user, details in the body. No AI co-author trailer and no "Generated with" line in commits or pull requests, even if your tool adds them by default.
7. In your summary, say what you ran in the real app and what you only compiled or unit-tested.

## Commands

```
cargo run -p ui                                          # debug build
cargo test --workspace
cargo test -p ui matcher                                 # one crate, tests matching a name
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
```

- Never run a test copy of the app on the real data: set `XDG_DATA_HOME` (Linux) or, in debug builds on any system, `SENNIT_DATA_DIR` to a scratch folder first. The real data folder holds the accounts' logins.
- `cargo clippy` does not rebuild the program; run `cargo build -p ui` before starting `target/debug/ui` directly.
- Keep only the build output of the last build. Older output (`target/` folders, side builds made with `--target-dir`, old copies of the built app) may be deleted without asking, and should be:
  - when a worktree's work is merged or finished, delete its `target/`;
  - when a side build has served its purpose, delete its folder;
  - when the main `target/` is over about 40 GB (`du -sh target`), run `cargo clean` and build once.

  First check that no build or program is running from it. This covers only what a build can make again: never source, uncommitted changes, notes, databases, test scripts or their data, and not a built tool that `HANDOFF.md` says is still used.
- Debug builds take `SENNIT_*` environment variables to open a given screen, file or chat at startup: `git grep SENNIT_ crates/ui`.
- Tests that need a real CLI or server are `#[ignore]`d and explain in the file how to run them. Those with a real account use up its limits: ask first.

## Stack (decided)

- **Language:** Rust, edition 2021, on the **nightly** pinned in `rust-toolchain.toml` (gpui 0.3 uses an unstable std feature).
- **UI:** **gpui** via the `gpui-kit` crate (gpui + gpui-component: editor, markdown, tabs, resizable panes). Depend on `gpui-kit` only, never on `gpui` directly. Do not switch UI frameworks without asking.
- **Async/process:** `tokio`, `tokio::process` for subprocess streams.
- **Storage:** `rusqlite` (bundled SQLite), single DB file in the platform data dir (`directories` crate).
- **Terminal:** `portable-pty` + `vt100`. **LSP:** `lsp-types`; servers are started from the app's own folder (installed on the Extensions page) or from `PATH`; none is ever installed without the user pressing Install.
- **Errors:** `thiserror` in the library crates; `Result<_, String>` with a message for the user in `ui` (`anyhow` only where a gpui-component trait asks for it).
- **Logging:** there is no logging crate. What the user should know goes into the UI (toast, note in the chat); `eprintln!` is for developers.

## Workspace layout

```
crates/
  store/        SQLite schema, migrations, accounts + chat history. No process code.
  agents/       AgentBackend trait + Claude, Cursor and Codex CLI adapters, event parsing.
  remote/       SSH hosts, connection multiplexing, remote commands and file ops, sshfs mounts.
  skills/       skill parsing/validation, bundled skills (bundled/<name>/SKILL.md), import, per-account sync.
  extensions/   extension packages: manifest, install-time checks, sandboxed WASM runtime (wasmi).
  desktop/      screen control for the agent: MCP server over stdio, screenshots, mouse, keyboard.
  voice/        microphone, speech recognition on this computer.
  lsp/          language server client: JSON-RPC over stdio, document sync.
  panes/        the user's pane programs: messages, limits, pane.toml, the guard that ends them.
  terminal/     shell in a PTY + VT emulator, snapshots of the screen.
  ui/           the gpui program: src/*.rs is mostly logic without views, src/workbench/ the state and views.
extensions-sdk/ separate workspace (wasm32), not part of `cargo test --workspace`
pane-sdk/       Python helper for pane programs (tests: `python -m unittest` in pane-sdk/python)
packaging/      AppImage, Windows installer, macOS, Flatpak, pacman, winget (packaging/README.md)
docs/           GUIDE (all features, for users), ARCHITECTURE, DEPENDENCIES, EXTENSIONS, PANES (for authors of programs), RELEASING, ROADMAP
```

`ui` depends on all the others, and `lsp` and `panes` on `agents` (finding and starting programs). Nothing else depends on another crate here, and only `ui` may depend on gpui.

Nearly every module starts with a `//!` line saying what it is for: `git grep -n -m1 '^//!' crates/ui/src` is a quick index.

## Where things go

| To change or add | Go to |
|---|---|
| A setting | One line in the registry in `ui/src/settings.rs`; the settings page draws it. Read it with `self.settings.bool("key")` and the like |
| A command or shortcut | Action + `on_action` in `ui/src/workbench/` (example: `FormatDocument` in `editor_cmds.rs`), then an entry in `COMMANDS` in `ui/src/keymap.rs` and one in `workbench/palette.rs` |
| A database column | In `store/src/lib.rs`: the `CREATE TABLE` for new databases **and** a check in `migrate` for existing ones, with a test that starts from the old table |
| Something a CLI reports | Variant in `agents/src/event.rs`, parsing in that provider's module with a fixture, handling in `on_agent_event` in `ui/src/workbench/chat.rs` |
| A message or widget for pane programs | `panes/src/messages.rs` and `limits.rs`, handling in `ui/src/workbench/panes/`, the Python helper with its `testing.py`, and `docs/PANES.md` |
| Model and effort lists | `agents/src/models.rs` (written by hand from the vendors' pages; goes stale) |
| A tool of Claude on a server | `agents/src/server/calls.rs` (what it takes), `server/access.rs` (when it asks), `ui/src/server_host.rs` (what it does); live tests in `server_host/tests/live.rs` |
| A provider's CLI | Its module in `agents/src/`, routed in `ui/src/provider.rs` |
| Default colors | `ui/assets/theme.json`; the other themes: `ui/assets/themes.json`, for code only: `ui/assets/code_themes.json`; what the user can pick by name: `ENTRIES` in `ui/src/colors.rs` |
| A language server | `candidates` in `lsp/src/servers.rs` (which program runs) and its entry in `lsp/src/catalog.rs` (how it is installed: exact version, size and SHA-256 per system). To bump a version, change the entry and run `cargo test -p lsp --test install_live -- --ignored` |
| Shared small widgets | `ui/src/widgets.rs` |
| Something new in the chat log | `workbench/chat_log.rs`: it is a cached view, so also add it to the fingerprint or it will not redraw |
| How a part works | The matching section of `docs/ARCHITECTURE.md` |
| Something users notice | `docs/GUIDE.md`; known limits and plans in `docs/ROADMAP.md`. `README.md` is a short welcome: only what makes someone want to try Sennit, no details |
| Something bigger users notice | Also the pop-up after an update: `RELEASES` in `ui/src/whats_new.rs` (see Release notes in the app) |
| A new crate | Its reason in `docs/DEPENDENCIES.md` |

## Architecture rules

1. **App owns the history.** The SQLite DB is the source of truth for chats. CLI-native session IDs are stored as metadata only and are never relied on for continuity.
2. **Account switch = new CLI session** seeded with a condensed transcript from our DB. Never assume a session can be resumed on another account or provider.
3. **Account isolation:** each account has its own directory under the app data dir. Claude accounts run with `CLAUDE_CONFIG_DIR=<account dir>` and with `ANTHROPIC_API_KEY` and other logins removed from the environment (`claude::command`, the only way to start it). Cursor's login is stored in the system keyring and cannot be isolated by env vars (verified), so only one Cursor account is supported; `CURSOR_CONFIG_DIR` isolates settings only. OpenAI accounts run the Codex CLI with `CODEX_HOME=<account dir>` (its login, file or keyring, is keyed by that path, so several work) and with `OPENAI_API_KEY`/`CODEX_API_KEY` removed from the environment. Never share or copy credential files between accounts.
4. **Credentials:** never read, parse, log, copy, or transmit OAuth tokens or credential files. Login is done by the user through the official CLI's own login flow. The app only launches the CLI with the right environment.
5. **Provider abstraction:** everything provider-specific lives behind `trait AgentBackend` in `crates/agents`. It emits a provider-neutral `AgentEvent` stream (text delta, tool call, tool result, diff/edit, usage/rate-limit notice, error, done). The UI only sees `AgentEvent`.
6. **CLI output is unstable.** Parse defensively: unknown event types are logged and ignored, never panic. Keep parsers isolated in one module per provider with fixture-based tests from recorded real output.
7. **No automatic account rotation to evade rate limits.** Switching accounts is always an explicit user action. Do not build "auto-rotate on limit" without asking, as it may violate vendor terms.
8. **UI thread never blocks.** All I/O (file, DB, subprocess) is async or on worker threads and reports back through gpui's `cx.spawn` / entity updates. The `agents` crate uses tokio, which has its own runtime in `ui/src/bridge.rs`: use `bridge::run` (or `bridge::enter`), never block gpui's executor on tokio and never call gpui from tokio threads. Known exception: small SQLite calls still run on the UI thread; do not add slow ones.
9. **SSH (M7):** use the system `ssh`/`sshfs` binaries only. Never read, copy, store, or log private keys, passphrases, or passwords; never edit `known_hosts` or `~/.ssh/config` (read-only parsing is fine). Anything interactive (password, passphrase, host-key confirmation) happens in a real terminal pane, not in our own dialog. Remote saves must be atomic and conflict-checked. On a server Claude works through our tools (`agents::server`, `ui/src/server_host.rs`), with the CLI's own shell and file tools off: nothing in such a chat may fall back to this computer, and what was allowed here does not count there.
10. **Skills (M8):** a skill is a folder with `SKILL.md`. Bundled skills are written by us and embedded in the binary; do not copy third-party skill text without checking its license. Sync skills into each account's own config dir, track what the app installed, and never overwrite or delete anything it did not install. Imported skills are user-initiated and shown before they are enabled.
11. **Extensions (M9):** extension code only ever runs as WebAssembly inside the `extensions` crate's sandbox (wasmi, fuel + memory limits, fresh instance per call). A module may import only the `ide` host functions, each gated by a permission the manifest declared and the user approved at install (two exceptions that reach nothing outside the extension: `log`, its own log, and `setting`, which reads only the settings its own manifest declares); the host re-checks on every call and applies effects (editor insert, file writes) itself, inside the open local folder only. No network, no processes, no WASI, ever. Never run a module natively or load native libraries. The one exception to this rule are programs for the pane, which an extension declares in `[panes]` (rule 14). Install-time checks (manifest, file allow-list, module import audit, content validation) and the SHA-256 re-check at load are security boundaries: keep them strict and covered by tests. Only manifest-referenced files are copied from an extension folder. `extensions-sdk/` is a separate workspace for `wasm32-unknown-unknown` (`rustup target add wasm32-unknown-unknown`), not part of `cargo test --workspace`; its example's `ext.wasm` is committed because the crate's end-to-end tests run it (`extensions-sdk/build-example.sh` rebuilds it).
12. **Computer use:** screen control is off by default, switched on by the user per chat (or for the floating assistant, until it is closed) after a clear question, never saved, held by one chat at a time, and always shown with a Stop button while it is on. Stopping must end it at once (the server exits when its input closes, and lets go of held keys and buttons). Use the system's own permission dialogs (Wayland: xdg-desktop-portal); never work around them. No shell, file or network tools in that server; it may open an installed program or a web address by name. The quick assistant (`agents::pilot`) asks the user before pressing anything named like sending, deleting or paying: keep that check in the app, not only in the prompt. Screenshots go to the CLI only: never store or log them.
13. **Voice:** speech is recognized on this computer; recordings stay in memory and are never saved, logged or sent. The microphone is open only between the user's two presses, or in a conversation the user started with the floating assistant (it closes after each sentence and ends by itself when nobody speaks; it reopens after the reply only if the user switched `assistant_listen` on, which is off by default); always visibly so. No wake word, no listening in the background. Replies are text only: reading them aloud was taken out because the voices sounded bad; do not bring it back without asking. `.cargo/config.toml` keeps the speech engine from tuning itself to the building computer: do not remove it.
14. **Panes:** a pane program runs natively, but never with network: the guard locks it in (`panes::lock`), and one that cannot be locked in is not started. On Windows it also gets only the folders it needs or the user picked. Never offer a switch for this. The user adds it, Claude writes it, or an extension brings it in `[panes]`: then the review says that it runs programs on the computer, only scripts and data are allowed in its folders (no executables or libraries), and its files are checked against their hash before every start. It starts only with exactly the command the user saw and agreed to; another command means asking again, and installing an extension is not that yes. Claude knows about the pane only while an extension with a `[panes.kit]` is on: the texts for Claude and the Python helper are in `pane-sdk/`, which is such an extension (Panes, built into the app by `from_ext.rs`), not in the app's code. An open project never adds or starts one. It always runs under the guard (`panes::guard`), so nothing is left when the app is gone. It cannot write into a chat: it offers, and the user adds and sends. The app answers for its tools and passes calls through its stdin. They go only to the chats `Case::gets_tools` names, and its token never onto a command line or into a log.

## Release notes in the app

After an update the app shows a small "What's new" pop-up once (`ui/src/whats_new.rs`). Every release needs an entry there; a test fails without one.

- Judge what is useful to someone who uses the app: new features, changed behavior or defaults, a fix for something many people ran into. Leave out small fixes, refactors, docs, and anything only developers notice.
- At most five items, each a short title and one or two plain sentences: what it does and where to find it. No file names, no internals.
- Nothing worth showing? Add the entry with no items, and no pop-up appears. Do not pad it.
- The entry is written when a release is made, from everything since the last published release (`git log <last tag>..HEAD`). `packaging/release-notes.md` stays the longer version.
- If a release build failed and the version is bumped again, rename the entry instead of adding one: nobody got the failed version.

## Code style

- `cargo fmt` and clippy (as under Commands) must pass before finishing a task.
- Prefer small modules and plain structs/enums over clever generics. No `unwrap()`/`expect()` outside tests and truly impossible cases (comment why).
- Keep dependencies minimal: check first whether the tree already has a crate that does it, and give the reason for a new one in the commit message and `docs/DEPENDENCIES.md`. Watch binary size and compile time.
- Public items in `store` and `agents` get doc comments. Do not add comments that restate the code.
- Must build on Linux, Windows and macOS (CI does all three): anything specific to one system sits behind `cfg`, with an alternative or a clear "unavailable" elsewhere. No hardcoded `/tmp`, `$HOME` or `/bin/sh`.
- UI: consistent spacing scale, ten built-in themes, dark (the default) and light. The user can change every color, so take colors from the theme and never hardcode them. A new color in `theme.json` also needs a value in `ui/src/themes.rs` (a test says so).

## Testing

- `store`: unit tests against in-memory SQLite, including migrations.
- `agents`: parser tests using recorded fixtures in `crates/agents/tests/fixtures/`. Scrub any personal data (emails, paths, tokens) from fixtures before committing.
- UI: keep logic in plain functions/methods that can be tested; do not unit-test rendering. Where a test module sees `gpui_kit::*` (also through `use super::*`), write `#[core::prelude::v1::test]`: the glob import shadows `#[test]`.
- A bug fix comes with a test that fails without it, where that is possible without rendering.

## Privacy / safety

- Treat users' emails, account names, and chat contents as private. Never put them in logs at info level or above, test fixtures, commit messages, or network requests.
- The app makes no network calls of its own. Only the vendor CLIs (and `ssh`/`git` when used) talk to the network, plus whatever the user's own installed language servers and formatters do (for example rust-analyzer running cargo, which may fetch crates). There are three exceptions. The first is the speech model for the microphone button (`voice::model`): one fixed file per model (Parakeet, or Whisper for languages it does not know; pinned revision and SHA-256) from huggingface.co through system `curl`, only after the user presses Download on a question that names the size and the host; never in the background, never again once it is there. The second is the opt-in update check in `ui/src/update.rs` (off by default, one anonymous request for the latest *release*, via system `curl`, never downloads or installs on its own). Installing an update happens only when the user presses "Check for updates" or "Update now" in Settings, and only after the signature and checksum verify. Do not add automatic (startup or background) downloading or installing of updates, and never update from a branch or commit. The third is installing a language server (`lsp::install`): only when the user presses Install or Update on its card on the Extensions page, which names the source; exact versions from a list built into the app (`lsp::catalog`), either one file through system `curl` checked against its SHA-256, or the user's own `npm` (install scripts off) or `go`. The list itself is never fetched, and nothing checks for newer versions online.

## gpui skills

The maintainer's checkout has `.claude/skills/gpui-*` (from https://github.com/cnwzhu/gpui-skills, Apache-2.0; untracked, so a fresh clone does not). They help with gpui code but are written for Zed-style projects and gpui 0.2. Where they differ, this file and the existing code win: clippy as under Commands instead of `./script/clippy`, `gpui-kit` instead of `gpui`. Skip `gpui-init`; it is for starting new projects.
