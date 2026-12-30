<!-- 0.1.32 -->
| Your system | Download |
|---|---|
| Windows | the `.exe` |
| Linux | the `.AppImage` |
| macOS (Apple Silicon and Intel) | the `.dmg` |

`SHA256SUMS` and `SHA256SUMS.sig` are for Sennit's own updater, which uses them to check a download. You don't need them.

## Panes: programs beside your chat

- **A program can fill a column** to the right of the chat or the editor: a chart to point at, test results, a backtest. Open it with the frame button in the title bar.
- **Claude can use it too.** Install **Panes** on the Extensions page (it comes with the app and needs Python). Claude then opens your programs when they fit, writes small ones for the task at hand, and uses their tools.
- **Your own programs**: Settings > Panes > Add from folder, or Add by hand. How to write one is in [docs/PANES.md](https://github.com/NotExenis/Sennit/blob/main/docs/PANES.md).
- **Extensions can bring programs** for the pane. These run outside the sandbox other extension code runs in, so install only extensions you trust.
- **You decide what runs.** Sennit shows the command and asks before it runs one, and asks again if the command changes. Pane programs have no internet. On Windows they can also read only their own folder, the open project, Python and folders you allow. On Linux and macOS they can otherwise do what you can.

Thanks to DVvolk, who built this.

## Writing code

- **Descriptions next to the suggestions**, instead of above the list.
- **Basic code blocks**: functions, classes, loops and more in eleven languages, with or without a language server.
- Suggestions from language servers come with their arguments as places to fill in with Tab.

## Fixed

- Right after the start, or after adding the first Claude account, Claude was refused everything instead of asking you.
- When Claude cannot ask for permission, it now stops and leaves the decision to you.

## Good to know

- Panes were tried by hand on Windows and Linux. On macOS only the automatic tests ran. If something does not work as described, please report it.
- On Windows with 0.1.25 or 0.1.26, updating from inside Sennit does not work: download the `.exe` here once. Your accounts, chats and settings stay. Versions up to 0.1.12 need this on every system.
- macOS asks you to allow the app once: System Settings > Privacy & Security > Open Anyway.
