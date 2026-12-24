# CLAUDE.md

Guidance for AI coding assistants (and humans) working in this repository. If an untracked, local `HANDOFF.md` exists, read it at the start of a session and update it before you finish; it is a private notes file and is not part of the project.

## Project

A lightweight, clean-looking, native Rust code editor (VS Code-like) with a built-in AI chat panel. It lets you register **multiple paid accounts** (several Claude subscriptions, a Cursor subscription, openai), pick which one to use per chat, and keep **one shared chat history** across all of them.

Core constraint: **no API keys and no direct calls to vendor HTTP APIs.** All AI access goes through the vendors' official CLIs run as subprocesses, each with its own isolated config/auth directory per account.

## Stack (decided)

- **Language:** Rust (stable, edition 2021 or newer).
- **UI:** **gpui** via the `gpui-kit` crate (gpui + gpui-component: editor, markdown, tabs, resizable panes). Chosen over iced for polish and editor quality. **Requires a nightly toolchain**, pinned in `rust-toolchain.toml` (gpui 0.3 uses an unstable std feature). Do not switch UI frameworks again without asking.
- **Async/process:** `tokio`, `tokio::process` for subprocess streams. `portable-pty` only if a CLI needs a real PTY.
- **Storage:** `rusqlite` (bundled SQLite), single DB file in the platform data dir (`directories` crate).
- **Serialization:** `serde`, `serde_json`.
- **Errors/logging:** `thiserror` in libraries, `anyhow` in the app binary, `tracing` for logs.
- **Terminal:** `portable-pty` + `vt100` in the `terminal` crate. **LSP:** the `lsp` crate with `lsp-types`; only servers already installed are started, never downloaded.

## Workspace layout

```
sennit/
  Cargo.toml            # workspace
  crates/
    store/              # SQLite schema, migrations, accounts + chat history. No UI, no process code.
    agents/             # AgentBackend trait + Claude, Cursor and Codex CLI adapters, event parsing. No UI.
    remote/             # (M7, S1/S2 built) SSH hosts, connection multiplexing, remote file ops. No UI.
    skills/             # skill parsing/validation, bundled skills (bundled/<name>/SKILL.md), folder import, per-account sync. No UI.
    extensions/         # (M9) extension packages: manifest, install-time checks, sandboxed WASM runtime (wasmi), snippets/theme validation. No UI.
    desktop/            # screen control for the agent: MCP server over stdio, screenshots, mouse, keyboard. No UI.
    voice/              # microphone, speech recognition on this computer (whisper.cpp), reading aloud. No UI.
    lsp/                # language server client: installed servers only, JSON-RPC over stdio, document sync. No UI.
    terminal/           # shell in a PTY (portable-pty) + VT emulator (vt100), snapshots of the screen. No UI.
    ui/                 # gpui binary: the whole frontend (workbench views, editor, chat, accounts)
  docs/PLAN.md          # roadmap and milestones
  CLAUDE.md
```

Dependency direction: `ui -> desktop`, `ui -> voice`, `ui -> lsp`, `ui -> extensions`, `ui -> agents`, `ui -> store`, `ui -> skills`, `ui -> terminal`. `agents` and `store` must never depend on gpui or any UI crate.

## Architecture rules

1. **App owns the history.** The SQLite DB is the source of truth for chats. CLI-native session IDs are stored as metadata only and are never relied on for continuity.
2. **Account switch = new CLI session** seeded with a condensed transcript from our DB. Never assume a session can be resumed on another account or provider.
3. **Account isolation:** each account has its own directory under the app data dir. Claude accounts run with `CLAUDE_CONFIG_DIR=<account dir>`. Cursor's login is stored in the system keyring and cannot be isolated by env vars (verified), so only one Cursor account is supported; `CURSOR_CONFIG_DIR` isolates settings only. OpenAI accounts run the Codex CLI with `CODEX_HOME=<account dir>` (its login, file or keyring, is keyed by that path, so several work) and with `OPENAI_API_KEY`/`CODEX_API_KEY` removed from the environment. Never share or copy credential files between accounts.
4. **Credentials:** never read, parse, log, copy, or transmit OAuth tokens or credential files. Login is done by the user through the official CLI's own login flow. The app only launches the CLI with the right environment.
5. **Provider abstraction:** everything provider-specific lives behind `trait AgentBackend` in `crates/agents`. It emits a provider-neutral `AgentEvent` stream (text delta, tool call, tool result, diff/edit, usage/rate-limit notice, error, done). The UI only sees `AgentEvent`.
6. **CLI output is unstable.** Parse defensively: unknown event types are logged and ignored, never panic. Keep parsers isolated in one module per provider with fixture-based tests from recorded real output.
7. **No automatic account rotation to evade rate limits.** Switching accounts is always an explicit user action. Do not build "auto-rotate on limit" without asking, as it may violate vendor terms.
8. **UI thread never blocks.** All I/O (file, DB, subprocess) is async or on worker threads and reports back through gpui's `cx.spawn` / entity updates. The `agents` crate uses tokio: run a tokio runtime on its own thread and bridge events into gpui over a channel; never block gpui's executor on tokio and never call gpui from tokio threads.

9. **SSH (M7):** use the system `ssh`/`sftp` binaries only. Never read, copy, store, or log private keys, passphrases, or passwords; never edit `known_hosts` or `~/.ssh/config` (read-only parsing is fine). Anything interactive (password, passphrase, host-key confirmation) happens in a real terminal pane, not in our own dialog. Remote saves must be atomic and conflict-checked.
10. **Skills (M8):** a skill is a folder with `SKILL.md`. Bundled skills are written by us and embedded in the binary; do not copy third-party skill text without checking its license. Sync skills into each account's own config dir, track what the app installed, and never overwrite or delete anything it did not install. Imported skills are user-initiated and shown before they are enabled.
11. **Extensions (M9):** extension code only ever runs as WebAssembly inside the `extensions` crate's sandbox (wasmi, fuel + memory limits, fresh instance per call). A module may import only the `ide` host functions, each gated by a permission the manifest declared and the user approved at install; the host re-checks on every call and applies effects (editor insert, file writes) itself, inside the open local folder only. No network, no processes, no WASI, ever. Never run extension code natively or load native libraries. Install-time checks (manifest, file allow-list, module import audit, content validation) and the SHA-256 re-check at load are security boundaries: keep them strict and covered by tests. Only manifest-referenced files are copied from an extension folder. `extensions-sdk/` is a separate workspace for `wasm32-unknown-unknown` (`rustup target add wasm32-unknown-unknown`), not part of `cargo test --workspace`; its example's `ext.wasm` is committed because the crate's end-to-end tests run it (`extensions-sdk/build-example.sh` rebuilds it).
12. **Computer use:** screen control is off by default, switched on by the user per chat (or for the floating assistant, until it is closed) after a clear question, never saved, held by one chat at a time, and always shown with a Stop button while it is on. Stopping must end it at once (the server exits when its input closes, and lets go of held keys and buttons). Use the system's own permission dialogs (Wayland: xdg-desktop-portal); never work around them. No shell, file or network tools in that server; it may open an installed program or a web address by name. The quick assistant (`agents::pilot`) asks the user before pressing anything named like sending, deleting or paying: keep that check in the app, not only in the prompt. Screenshots go to the CLI only: never store or log them.
13. **Voice:** speech is recognized on this computer; recordings stay in memory and are never saved, logged or sent. The microphone is open only between the user's two presses, or in a conversation the user started with the floating assistant (it closes after each sentence and ends by itself when nobody speaks; it reopens after the reply only if the user switched `assistant_listen` on, which is off by default); always visibly so. No wake word, no listening in the background. Replies are read aloud only by the system's own voice. `.cargo/config.toml` keeps the speech engine from tuning itself to the building computer: do not remove it.

## Dependencies added for voice (justification)
`whisper-rs` (whisper.cpp, about 2 MB; needs `cmake` and a C++ compiler to build), `whisper-rs-sys` (already in the tree through it; pinned exactly, because `crates/voice/parakeet/` is built against its engine's headers) and `cc` as a build dependency (already in the tree; compiles Parakeet), `cpal` (microphone on macOS and Windows only; Linux runs `pw-record`, `parecord` or `arecord`, so no sound library is linked), `sha2` (already in the tree).

## Dependencies added for computer use (justification)
`enigo` (mouse and keyboard on macOS, Windows and X11), `xcap` (screenshots on macOS and Windows only; on Linux it would link PipeWire), `ashpd` (the Wayland portals; already in the tree through gpui, keep its `async-io` feature: `tokio` would change it for gpui too), `wayland-client`/`wayland-protocols` (size of the whole desktop), `x11rb` (X11 screenshots), `global-hotkey` (the assistant's shortcut on macOS, Windows and X11: small, and three system APIs we would otherwise write by hand), `async-io`, `futures-lite`, `windows-sys`, `image`, `base64` (all already in the tree).

## Dependencies added for extensions (justification)
`wasmi` (WebAssembly interpreter: small, no JIT, fuel metering, validates modules; chosen over wasmtime for binary size and attack surface), `toml` (manifest), `sha2` (integrity hashes), `lsp-types` and `anyhow` for the UI (already in the tree through gpui-component; needed to implement its `CompletionProvider`), `serde_json` in ui (theme namespacing), `wat` as a dev-dependency (WebAssembly test modules in text form).

## Dependencies added for editor features (justification)
`lsp-types` and `serde` in `lsp` (already in the tree through gpui-component; the LSP message types), `image` in ui (pasted images: decode, scale, re-encode; image tabs read the size from the header; already in the tree through gpui, whose features include ours), `base64` in agents (images sent inline to the Claude CLI; already in the tree through `remote`).

## Dependencies added for search and file style (justification)
`regex` (project search patterns; already in the tree through gpui), `ignore` (walks folders the way git sees them, `.gitignore` rules are too subtle to write by hand; was already built for a proc macro) and `globset` (comes with `ignore`; `.editorconfig` section names) in ui.

## Code style

- `cargo fmt` and `cargo clippy --all-targets -- -D warnings` must pass before finishing a task.
- Prefer small modules and plain structs/enums over clever generics. No `unwrap()`/`expect()` outside tests and truly-impossible cases (comment why).
- Keep dependencies minimal; justify any new crate in the PR/commit message and in the dependency list below. Watch binary size and compile time.
- Public items in `store` and `agents` get doc comments. Do not add comments that restate the code.
- UI: consistent spacing scale, one theme module, dark theme first, light theme second. No hardcoded colors outside `theme.rs`.

## Testing

- `store`: unit tests against in-memory SQLite, including migrations.
- `agents`: parser tests using recorded fixtures in `crates/agents/tests/fixtures/`. Scrub any personal data (emails, paths, tokens) from fixtures before committing.
- UI: keep logic in plain functions/methods that can be tested; do not unit-test rendering. In `ui` test modules write `#[core::prelude::v1::test]` (gpui-kit's glob import shadows `#[test]`).
- Run: `cargo test --workspace`.

## Privacy / safety

- Treat users' emails, account names, and chat contents as private. Never put them in logs at info level or above, test fixtures, commit messages, or network requests.
- The app makes no network calls of its own. Only the vendor CLIs (and `ssh`/`git` when used) talk to the network, plus whatever the user's own installed language servers and formatters do (for example rust-analyzer running cargo, which may fetch crates). There are two exceptions. The first is the speech model for the microphone button (`voice::model`): one fixed file per model (Parakeet, or Whisper for languages it does not know; pinned revision and SHA-256) from huggingface.co through system `curl`, only after the user presses Download on a question that names the size and the host; never in the background, never again once it is there. The second is the opt-in update check in `ui/src/update.rs` (off by default, one anonymous request for the latest *release*, via system `curl`, never downloads or installs on its own). Installing happens only when the user presses "Check for updates" or "Update now" in Settings, and only after the signature and checksum verify. Do not add automatic (startup or background) downloading or installing of updates, and never update from a branch or commit.

## Commands

```
cargo run -p ui
cargo test --workspace
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
```

## Session workflow

1. Read `docs/ARCHITECTURE.md` and `docs/ROADMAP.md` (and a local `HANDOFF.md` if you have one).
2. Keep to the task; ask before expanding scope or changing a "decided" item above.
3. Run the checks below before finishing, and update the docs your change touches.
4. Do not commit unless asked.

## Claude Code skills installed in this repo
`.claude/skills/gpui-*` (11 skills from https://github.com/cnwzhu/gpui-skills at commit 393a3da, Apache-2.0: gpui-init, -fundamentals, -entities, -elements, -styling, -actions, -async, -patterns, -testing, -troubleshooting, -code-quality). Use them when writing gpui code. They are written for Zed-style projects: **in this repo follow this file instead where they differ** (use `cargo clippy --workspace --all-targets -- -D warnings`, not `./script/clippy`; we depend on `gpui-kit`, never on `gpui` directly; tests in `ui` use `#[core::prelude::v1::test]`). Skills are loaded when Claude Code starts, so restart the session after installing or updating them.
