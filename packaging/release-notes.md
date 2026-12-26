<!-- 0.1.24 -->
| Your system | Download |
|---|---|
| Windows | the `.exe` |
| Linux | the `.AppImage` |
| macOS (Apple Silicon and Intel) | the `.dmg` |

`SHA256SUMS` and `SHA256SUMS.sig` are for Sennit's own updater, which uses them to check a download. You don't need them.

## New: Agent view

A second layout for working with AI: your chats on the left, the open chat in the middle, and the files it changed, with their diffs, on the right. Switch between **Editor** and **Agent** at the top of the window, or with Ctrl+E. Each keeps its own panels and widths, and Sennit starts in the one you closed it in.

## New: What's new after an update

After an update, Sennit shows the bigger changes once in a small pop-up. You can read them again in Settings > About.

## Better: Proof view is stricter

- **Proven** now means a test really failed without the change. A change that only stops the project from compiling is marked **build only**.
- **Not read** is new: your check never looks at that file, so it can't say anything about it. Sennit no longer offers to take such changes out.
- What a failed test leaves behind (a lock file, a database) no longer makes later changes look proven.

## Fixed

- The on-screen assistant's round button no longer comes back by itself when Sennit starts.

## Good to know

- Versions up to 0.1.12 can't update to this one by themselves: download it here once.
- This was tried by hand on Linux only. Windows and macOS are built and tested automatically, so please report what breaks. macOS asks you to allow the app once: System Settings > Privacy & Security > Open Anyway.
