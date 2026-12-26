# Roadmap

Working notes on where the project is going. Not a promise.

## Platforms and releases

- **Old name:** `claude-ide`, the name up to 0.1.12, remains only where existing installs need it: their
  data folder, the signing namespace and copies of the release files. Drop the copies once nobody
  updates from 0.1.12.
- **Windows**: CI builds and tests it and releases have an installer, but nobody has reported using the
  app there: run the UI and fix what breaks; ConPTY terminal polish; decide how to ship remote work
  without OpenSSH multiplexing (a persistent `ssh` process speaking a small protocol would fix it).
- **macOS**: CI builds and tests it and releases have a universal dmg, also untried by hand: platform
  shortcuts, `macFUSE`/`sshfs` handling, the in-app update.
- **Code signing**: Windows (a free option for open source is SignPath Foundation; otherwise
  Azure Trusted Signing) and macOS notarization. Until then installers show warnings.
- **Pin CI actions to commit SHAs** (they use version tags now) and add `cargo deny` / dependency review.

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

- Agent view: the changed files of a reply are only kept until Sennit closes, so that pane starts empty.
- Proof view: show how much of each attempt is proven on the Attempts page; changes an agent made with
  shell commands (only edits its CLI reports are checked now).

## Known limits

- Cursor allows one login per machine (it keeps it in the system keyring), so one Cursor account.
- By default Claude runs commands without asking; deleting is always asked (optionally also each account's first command on a PC). Cursor and Codex cannot ask for permission during a reply. Claude can, except in the assistant on screen, in a chat started with its own `--settings`, and with an older Claude Code: there the app asks after the reply and then resumes the session.
- Release binaries are large (~58 MB) mostly because of tree-sitter grammars and the GPU stack.
