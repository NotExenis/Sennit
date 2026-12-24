# Roadmap

Working notes on where the project is going. Not a promise.

## Before a first public release

- **Name:** Sennit (`sennit` for the program, files and developer variables). `claude-ide`, the
  name up to 0.1.12, remains only where existing installs need it: their data folder, the signing
  namespace and copies of the release files. Drop the copies once nobody updates from 0.1.12.
- **Windows**: run the UI and fix what breaks (it type-checks but has not been run); installer
  and code signing; app icon; ConPTY terminal polish; decide how to ship remote work without
  OpenSSH multiplexing (a persistent `ssh` process speaking a small protocol would fix it).
- **macOS**: build the UI, platform shortcuts (Cmd), `macFUSE`/`sshfs` handling, signing and
  notarization.
- CI on all three systems (workflow in `.github/workflows`), release packages with
  `THIRD_PARTY_LICENSES.txt` (done: AppImage + Windows installer; macOS `.app` later).
- **Code signing**: Windows (a free option for open source is SignPath Foundation; otherwise
  Azure Trusted Signing) and macOS notarization. Until then installers show SmartScreen warnings.
- **Pin CI actions to commit SHAs** (they use version tags now) and add `cargo deny` / dependency review.
- **Updates stay user-driven.** Possible later: an in-app "download and verify" flow that checks a
  signature (not just a hash) before running an installer, still only for tagged releases and only
  when the user clicks. Never from a branch or commit.

## Product

- Computer use and the assistant on screen: run them on macOS and Windows; interrupt a reply by talking; buttons by
  name on Windows (UI Automation) and macOS; the pointer there; a live screen stream instead of screenshots; keeping the bubble out of Claude's screenshots (macOS and Windows can); a better voice than
  espeak-ng on Linux.
- Language servers: code actions (quick fixes), signature help, document symbols / outline,
  workspace symbol search; lighter markdown rendering for very long chats; terminal splits beyond
  two side by side; the same file in both halves of a split editor.
- Extension API v2: per-extension settings, keybindings, hover and definition providers, language
  servers, snippet tab stops, state between calls, a gallery with signatures.
- Remote: trash instead of permanent delete, agent shell commands on the server.

## Known limits

- Cursor allows one login per machine (it keeps it in the system keyring), so one Cursor account.
- Headless agents cannot ask for permission mid-run. By default Claude runs commands without asking; deleting is always asked (optionally also each account's first command on a PC). The agent is told to try another way when refused, and the app asks after the turn only when it still needs permission, then resumes the session. Cursor has no such flow.
- Release binaries are large (~58 MB) mostly because of tree-sitter grammars and the GPU stack.
