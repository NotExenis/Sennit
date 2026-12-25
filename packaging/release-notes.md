<!-- 0.1.23 -->
| Your system | Download |
|---|---|
| Windows | the `.exe` |
| Linux | the `.AppImage` |
| macOS (Apple Silicon and Intel) | the `.dmg` |

`SHA256SUMS` and `SHA256SUMS.sig` are for Sennit's own updater, which uses them to check a download. You don't need them.

## New: Claude asks while it works

When Claude needs your permission, it now waits and shows you the exact command or file above the message box. You answer, and the same reply goes on. Before, the command was refused and you heard about it afterwards. Deleting is asked every time, even after "Allow everything". This needs a recent version of the Claude program.

## New: Proof view

See which of the AI's changes your tests really notice. Click **Proof view** under "Agent changed files": Sennit takes out each change on its own, in a hidden copy of your project, and runs your test command.

- **Proven:** the check fails without the change.
- **Loose:** nothing noticed that it was gone. Let the AI write a test for it, take it out, or keep it as it is.

It needs a local git folder and a test or build command that passes. Checking uses none of your AI limits; letting the AI write a test does.

## Better

- **"Allow everything" now does what it says.** It also covers files outside your project and all tools of an MCP server. Changing files still needs "Agent edits on".
- **Refused commands are shown as refused,** with a red cross instead of a green checkmark.
- **A narrow chat is tidy again:** the controls under the message box line up, and usage is shorter.
- **Sonnet 5.6** is in the model list.

## Fixed

- An `ANTHROPIC_API_KEY` set on your computer is no longer passed to Claude accounts, so it can't be billed by accident.
- `git -C folder clean` could delete files without asking.

## Good to know

- "Run commands without asking" is on by default, and now also lets Claude open and change files outside your project without asking. You can turn it off in Settings.
- Versions up to 0.1.12 can't update to this one by themselves: download it here once.
- This was tried by hand on Linux only. Windows and macOS are built and tested automatically, so please report what breaks. macOS asks you to allow the app once: System Settings > Privacy & Security > Open Anyway.
