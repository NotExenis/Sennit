# Panes

The extension that lets Claude use the pane in Sennit. It comes with the app: install it on the Extensions page. Switched off, Claude does not know about the pane.

| File | |
|---|---|
| `agent.md` | What Claude is told in every chat that has the pane: when to use it |
| `guide.md` | What it reads before it writes a program |
| `drawing.md` | The same for programs that draw the pane themselves |
| `python/sennit_pane` | The Python helper, copied beside each program Claude writes and there for programs of other extensions |

Python 3.9 or newer has to be installed. Charts need matplotlib.

To make an extension that builds on it, see `docs/EXTENSIONS.md` in the repository of Sennit.
