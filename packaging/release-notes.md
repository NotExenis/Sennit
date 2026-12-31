<!-- 0.1.33 -->
| Your system | Download |
|---|---|
| Windows | the `.exe` |
| Linux | the `.AppImage` |
| macOS (Apple Silicon and Intel) | the `.dmg` |

`SHA256SUMS` and `SHA256SUMS.sig` are for Sennit's own updater, which uses them to check a download. You don't need them.

## Claude works on the server

- **Open a folder on a server** and Claude's commands, reading, searching and editing run there, over the SSH connection you already have. The chat shows `SSH: you@server`.
- **Nothing to install on the server**, and you do not sign in to Claude there. Your login stays on this computer.
- **It asks before it runs something**, and names the server. "Always allow" counts only for that server. Deleting always asks.
- **Signed in as root**, the chat says so. Then it asks before each change.
- **Stop** ends the command on the server too. If the connection is lost, nothing runs on this computer instead, and **Reconnect** lets the chat go on.
- Files you attach from this computer are copied to `~/.cache/sennit/attachments` on the server and stay there.
- Web access, your MCP servers and programs for the pane still run on this computer.

Cursor, OpenAI and the assistant on screen still work in a mount of the server's folder (`sshfs`). The chat says `Local (sshfs)`.

## Fixed

- Text printed when a server's shell starts could end up in files opened from it, or look like a change by someone else.

## Good to know

- Tried by hand on Linux. Windows and macOS have not been tried for this yet.
- On Windows with 0.1.25 or 0.1.26, updating from inside Sennit does not work: download the `.exe` here once. Your accounts, chats and settings stay. Versions up to 0.1.12 need this on every system.
- macOS asks you to allow the app once: System Settings > Privacy & Security > Open Anyway.
