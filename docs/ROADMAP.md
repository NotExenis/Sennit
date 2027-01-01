# Roadmap

Working notes on where the project is going. Not a promise.

## Platforms and releases

- **Old name:** `claude-ide`, the name up to 0.1.12, remains only where existing installs need it: their
  data folder, the signing namespace and the clean-up in the Windows installer.
- **Windows and macOS**: CI builds and tests both, and they have been run by hand, but they get far less use than
  Linux. What people report comes first.
- **Remote work on Windows** (later): its OpenSSH cannot share a connection, so every operation logs in again. A
  persistent `ssh` process speaking a small protocol would fix it.
- **Code signing**: Windows (a free option for open source is SignPath Foundation; otherwise
  Azure Trusted Signing) and macOS notarization. Until then installers show warnings.
- **winget**: the package is prepared; the first version still has to be submitted by hand.
- **Pin CI actions to commit SHAs** (they use version tags now) and add `cargo deny` / dependency review.

## Product

- Computer use and the assistant on screen: buttons by name on Windows (UI Automation) and macOS;
  its own pointer there; waiting until the screen is still on X11, macOS and Windows (a fixed time now); keeping the bubble out of Claude's screenshots (macOS and Windows can).
- Extensions (on hold), next steps: language servers, state between calls, a gallery with signatures.
  Snippets: a menu for choices.
- Remote (later): Cursor and OpenAI on the server itself, as Claude does. Their CLIs run here in an `sshfs` mount.
- Claude on a server: commands in the background end with the reply. Changes made by commands are not listed, only those
  made with its edit tools. Servers without `/proc` (macOS, BSD) may keep a child that left its session after Stop.
- Panes: use them by hand on Linux (X11, Wayland, AppImage) and macOS. Next steps: a pane in a window of its own, several panes per program,
  tools for Cursor and OpenAI, charts drawn by Sennit, a helper for Rust.

## Known limits

- Language servers installed on the Extensions page: Java, C#, AnTT and Blood (its server is the compiler itself) still have to be installed by hand, there is no clangd for Linux on ARM, and
  servers from npm need Node.js on the `PATH` the app was started with (on Linux, one set up only in `.bashrc`, like nvm's, is
  not seen when Sennit is started from the menu).
- TypeScript 7's own language server (`tsc --lsp`) is not used: it only answers when asked for problems, which Sennit does not do yet. Such projects are checked with TypeScript 5.9.
- Changes an agent makes with shell commands are found by comparing the folder before and after a reply. That needs a local git
  folder, and ignored files are left out. What you or another program change outside Sennit during a reply looks the same.
- The output of a command appears when it is done, not while it runs: the CLIs do not send it earlier. The to-do list is Claude only.
- "Apply" on a code block needs something in the file that looks like the block. New code goes in with "Insert at cursor".
- In a folder on a server, `@` does not list files or folders. Finding functions and types with `@` needs a running language server.
- Putting files back covers replies made with Sennit 0.1.31 or newer, and not folders on a server. Files over 512 KB are not kept. Outside git, and for files git ignores, only what the CLI reported counts. If the app crashes during a reply, that reply's files are not recorded. Going back to before a message you sent while a reply was running leaves what that reply changed.
- Searching all chats also finds text in versions that are not on screen, without saying so.
- Cursor allows one login per machine (it keeps it in the system keyring), so one Cursor account.
- By default Claude runs commands without asking; deleting is always asked (optionally also each account's first command on a PC). Cursor and Codex cannot ask for permission during a reply. Claude can, except in the assistant on screen, in a chat started with its own `--settings`, and with an older Claude Code: there the app asks after the reply and then resumes the session.
- Pane programs run with all the user's rights. Sennit asks again when the command changes, but does not notice changes in the program's files. On Linux and macOS a
  program that leaves its process group on purpose is not ended with the app.
- A pane program hears about files that Sennit or the agent's file tools wrote, not about those of shell commands and other programs.
- Release binaries are large (~58 MB) mostly because of tree-sitter grammars and the GPU stack.
- Rattle (`.rt`) is read with the Rust grammar, so the AnTT text inside contracts is mostly not colored, and folding can be off
  around it. AnTT files are not formatted: `antt fmt` needs the file's place in its project and does not take unsaved text (its language server does).
