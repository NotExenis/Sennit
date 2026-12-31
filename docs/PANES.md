# Writing pane programs

A pane is a column beside the editor or the Agent view that a program of yours fills: a chart of a
backtest, a tutor, the state of a training run. Sennit provides the window, and the program decides
what is in it, what a click does, and which **tools** Claude gets. It can be written in any language.

A pane program is ordinary software, but it has **no internet**, see [below](#what-a-program-cannot-do). Sennit shows
the command and asks before it runs one.

Claude knows about the pane only with the extension **Panes**, which comes with the app: install it on the
Extensions page. To give a program to others, make it [an extension](EXTENSIONS.md#programs-for-the-pane).

Used in the real app on Windows and Linux so far. On macOS the tests pass, but nobody has used it there yet.

- [Quick start](#quick-start) and [pane.toml](#panetoml)
- [Life of a program](#life-of-a-program) and [what a program cannot do](#what-a-program-cannot-do)
- [Widgets](#widgets), [pictures](#pictures) and [drawing it yourself](#drawing-it-yourself)
- [Offers, files and the clipboard](#offers-files-and-the-clipboard)
- [Tools for Claude](#tools-for-claude)
- [All messages](#all-messages) and [limits](#limits)
- [Other languages](#other-languages) and [differences per system](#differences-per-system)

## Quick start

With Python 3.9 or newer. Make a folder with a copy of `pane-sdk/python/sennit_pane` and two files.

`counter.py`:

```python
import sennit_pane as pane

clicks = 0

def count():
    global clicks
    clicks += 1
    show()

def show():
    pane.show(pane.text(f"Clicked {clicks} times", "title"), pane.button("Click", on_click=count))

show()
pane.run()
```

`pane.toml`:

```toml
name = "counter"
title = "Counter"

[command]
windows = ["python", "./counter.py"]
linux = ["python3", "./counter.py"]
macos = ["python3", "./counter.py"]
```

In the app: **Settings > Panes > Add from folder**, look at the command, **Add**, then **Start**.

What the helper can do is in [its README](../pane-sdk/python/README.md), including how to test a
program without the app. A complete example is
[`heatmap.py`](../pane-sdk/python/examples/heatmap.py). The rest of this page is what holds for
every language.

## pane.toml

| Field | |
|---|---|
| `name` | required: letters, digits and `-`, starting with a letter or digit, at most 43 characters. No other program in the list may have it, also not with other capitals |
| `title` | optional: one line of at most 80 characters |
| `[command]` | `windows`, `linux`, `macos`: the program and its arguments, as a list. A system that is left out is not supported |

The file has at most 64 KB. Name and title are read when the program is added, the command at every
start. If the command changed, the user is asked again.

**Paths.** The program works in the folder of the open project, not in its own. Sennit therefore
writes out the full path of what belongs to the program:

- the program itself, if it is a relative path or a file in the folder. Any other name is looked up on `PATH`;
- arguments that start with `./` (on Windows also `.\`). So write `./counter.py`. Plain `counter.py` would be
  a file of the open project, so it is refused if the folder has something of that name.

`python -m name` looks in the open project first. It works, but the question warns that a project could bring its
own `name`. Prefer a file with `./`.

Neither may lead out of the folder with `..`. There is no shell: no `&&`, no `~`, no variables.

## Life of a program

1. Sennit starts it and sends `hello`.
2. The program answers `ready` as its first message, within **120 seconds**, or it is stopped.
3. It sends what to show, and gets what the user does.
4. At the end comes `bye`. The program has **2 seconds** to finish, then it is ended along with
   everything it started. When the app quits it is about a tenth of a second, so save as you go.

- **Hidden** is not stopped. After `hidden` there is no need to draw; `shown` tells when to go on.
- **Start again** (the arrow in the pane) is a new process: send everything again.
- **A project on a server** (SSH): the program runs on the user's computer and is told of no project folder.
- **Another project:** the program is stopped. The new project gets the program that was last used
  there, at once if "Start with project" is on, otherwise when the user opens the pane.
- **Two windows** can run the same program at the same time, with the same `data_dir`.
- **Crash:** the last content stays, with the reason above it.

`data_dir` in `hello` is a folder for the program's own files. It exists already, and every project has
its own. Two windows can share it, so lock what you change.

What the program writes to **stderr** goes to its log ("Show the log" in the menu of the pane's
title), like the message `log`. The last 500 lines are kept, with up to 1,000 characters each.

`ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` and `CLAUDE_CODE_OAUTH_TOKEN` are taken out of the
program's environment.

## Widgets

`view` replaces everything shown with a tree of widgets. Sennit draws them in the user's theme.

| `type` | Fields (*optional*) | Sends |
|---|---|---|
| `column`, `row`, `scroll` | `children` | |
| `text` | `text`, *`style`*: `title`, `body`, `muted`, `code`, `markdown` | |
| `button` | `id`, `label`, *`disabled`* | `click` |
| `checkbox` | `id`, `label`, *`on`*, *`disabled`* | `toggle` |
| `input` | `id`, *`value`*, *`placeholder`* | `changed` while typing, `submit` on Enter |
| `slider` | `id`, `min`, `max`, `step`, `value` | `changed` while it moves, `submit` when let go |
| `select` | `id`, `options` (texts), *`value`* | `changed` |
| `table` | `id`, `columns`, `rows` (lists of texts; one that starts with ✓ is green, with ✗ red) | `click` with `row`, counted from 0 |
| `progress` | `value` from 0 to 1 | |
| `image` | `id`, *`hover`* | `point`, and `hover` if it is true |
| `divider` | | |

- An `id` has 1 to 200 bytes and is used once in a view.
- **What the user did stays** while the id does. Sending the same `value` or `on` again does not undo
  it, a different one changes it. The text of an `input` always belongs to the user.
- In a row that is too narrow, widgets go below each other. A `table` or `scroll` directly in the
  outermost `column` takes the height that is left.

## Pictures

`image` as a message brings the PNG or JPEG for the `image` widget with the same id, in any order.
A picture stays until another one comes with its id, also when no widget shows it, and all of them
share 256 MB. So use the same ids again.

`point` and `hover` count in pixels of the picture, from the top left, also when the user zoomed in
(Ctrl or Cmd and the wheel). `hover` comes at most 10 times a second.

## Drawing it yourself

After `canvas` the program fills the pane with its own pixels. `view` goes back to widgets.

This one draws a line where the mouse is:

```python
import sennit_pane as pane

width = height = line = seq = 0

def draw():
    global seq
    if width and height:
        seq += 1
        pixels = bytearray(b"\x20\x20\x28\xff" * (width * height))
        start = min(max(line, 0), height - 1) * width * 4
        pixels[start : start + width * 4] = b"\xff\x90\x30\xff" * width
        frame = {"type": "frame", "seq": seq, "format": "rgba", "width": width, "height": height}
        pane.send(frame, pixels)

@pane.on("size")
def resized(message):
    global width, height
    width, height = min(message["width"], 4096), min(message["height"], 4096)
    draw()

@pane.on("pointer")
def moved(message):
    global line
    line = int(message["y"])
    draw()

pane.send({"type": "canvas", "label": "A line that follows the mouse"})
pane.run()
```

**Frames**

- A `frame` is the whole canvas, in the pixels of the last `size`. `size` comes once at the start and
  then only when it changes, also while widgets are shown, so remember it.
- Every frame gets one `drawn` with its `seq`. Send the next one after that. `shown: true` comes once
  the window with the frame in it was handed to the screen.
- `shown: false`: the frame was skipped or is of no use. That is so while the pane is hidden, before
  `canvas`, when a newer frame came first, and when it could not be read.
- A frame of the wrong size is drawn at the top left, neither stretched nor centered, but answered
  with `shown: false`: draw it again in the new size.
- The last frame is kept and comes back with the pane by itself.

**Mouse.** Places are in pixels of the frame. A button that went down in the canvas always comes up
again, and while it is held, moves come from outside too, also with places below 0. `wheel` is in real
pixels: `dy` is positive when scrolling **up**.

**Keyboard.** The canvas gets it with a click or Tab, and `focus` says so. A letter gives both `key`
and `text`: take `key` for shortcuts and `text` for typing. `text` is finished text, also from input
methods and pasting. The Ctrl shortcuts a terminal would get, Tab and the shortcuts of extensions go
to the program; others, such as F11, stay with the app. **Shift+Escape** always gives the keyboard back.

## What a program cannot do

A program and everything it starts has **no internet and no local network**, not even connections to this computer, so
no database server either. Claude is not limited by this: it can fetch what the program needs and hand it over as a file.
The same goes for packages: install them before.

| | Windows | Linux and macOS |
|---|---|---|
| How | an AppContainer without the right to use the network | a seccomp filter that refuses sockets, and `sandbox-exec` |
| Read | its own folder, the open project, Python, Windows and most installed programs, and folders the user picked | everything the user can |
| Write | `data_dir`, the folder above it for all projects, and the folder for temporary files | everything the user can |
| Start other programs | only those that can run in an AppContainer. Often not: Git, Node, Cargo | yes, also without network |

- **`pick_folder`** asks the user for a folder that is elsewhere, such as one with market data. The program is started
  again and has it in `folders` of `hello`, under the same `id`. The user sees the folders in the settings and can take them
  away. Whole drives and the user's own folder are refused.
- **Claude can suggest a folder** when it opens the program (`folders` of its tool `open`, by the same `id`). The user sees the real path in the
  chat and has to agree. So write the `id` where Claude reads it, such as in what a tool returns while the folder is missing.
- **Its own folder** is the one with the `pane.toml`, all of an extension, or for a command added by hand the folders of the files it names.
- **A project that is a whole drive or the user's own folder** is not opened to it on Windows. The program then works in `data_dir`.
- **The access lists of these folders** get an entry on Windows that lets only this kind of program in. It stays there. Adding it takes up to a minute for a big folder, once. A file that
  is moved into such a folder from elsewhere on the drive keeps its old list, so the program cannot read it: copy it instead.
- **If the network cannot be refused,** the program is not started.
- **On Linux and macOS** a program that means harm could still change files that something else runs later, with network.

## Offers, files and the clipboard

- `offer` shows a card with a text for the chat, and a picture if you like. **Add to message** puts it in
  the message box; only the user can press that, and only the user sends it. A new offer replaces
  the one before. The text has at most 10,000 characters, and those that cannot be seen are taken out.
  `image` is the id of a picture that was sent, or `canvas` for the frame the user saw last.
- `open_file` opens a file of the project in the editor. Files outside of it are refused, also through
  links, and so are folders on a server.
- `copy` puts text on the clipboard.

These and `pick_folder` work only within **1 second** after the user did something in the pane: `click`, `toggle`,
`submit`, `point`, a choice in a `select`, `text`, a key press, or a mouse button on the canvas.
Moving the mouse, scrolling, typing in an `input` and dragging a `slider` do not count. Otherwise the program gets an `error`. A tool that Claude calls can
therefore not make an offer: return the text from the tool instead.

## Tools for Claude

A program can offer tools, which share their state with the pane. In Python:

```python
import sennit_pane as pane

notes = []

@pane.tool
def add_note(text: str) -> str:
    """Adds a note to the list the user sees."""
    notes.append(text)
    show()
    return f"{len(notes)} notes"

def show():
    pane.show(pane.text("Notes", "title"), *notes)

show()
pane.run()
```

The helper adds a tool `look`, which gives Claude what the user sees and the errors in clicks, timers and threads since the last time. In another language:

- Say `"tools": true` in `ready`.
- Answer `list_tools` with `{"tools": [...]}` and `call` with `{"content": [...], "isError": false}`, each as in
  [MCP](https://modelcontextprotocol.io/specification/2026-07-28/server/tools). If there is no such tool: `{"error": "..."}`.
- An answer is an `answer` message with the `id` of the question, and the JSON as the bytes after it. Answers may come in any
  order, and take as long as they need.

Claude knows the server as `pane-<name>`. When the user agrees to the command, Claude may use the tools
without asking, as the question says. That permission is for this program only and ends when the command
changes or the program is removed. It can be taken back under Settings, in the list of allowed tools.

**Claude can open the program itself.** It is told the title of every program in the list, so choose one that
says what the program is for ("Backtest lab" rather than "Lab"). Asked about a backtest, Claude opens it
in the same reply. The user is asked in the chat the first time, when the command changed, when another
program has to end for it, and when Claude suggests a folder for it.

**Claude can also write a program.** It is told when a pane helps, reads a guide first
(`guide.md` of the extension Panes in `pane-sdk`, and `drawing.md` for programs that move) and hands over a title, a sentence for the user and one Python file. The
question in the chat shows all three. After a yes the program is saved in `pane-programs/<name>` in Sennit's data
folder, with a copy of the Python helper, and opened. It is in the list under Settings like any other. Claude can
change its file and reload it without asking again, and is told about it only in the project it was written for.
Removing it from the list leaves the folder. Python has to be installed (`python` on Windows, `python3` elsewhere).

**After a change to its code** the program is started again by itself: when the reply is over, or at once
if none is running. The Python helper notices changes to the Python files that were loaded, as soon as they
can be read as Python; other programs send `outdated`. During a reply, Claude starts the program again itself (`restart`) and gets its changed
tools in the same reply. If it ends right away, Claude gets the last lines of its output, so write errors to
stderr. Keep what should survive this in `data_dir`.

**Who gets them:** chats with Claude that belong to the open project and work in its folder. Not: Cursor
and OpenAI, attempts, the assistant on screen, chats of other projects. The
program has to be ready when Claude starts on a reply, unless Claude opened it. When the user opens it
during a reply, Claude gets the tools with the next one.

## All messages

Each message is **one line of JSON** in UTF-8 with a `type`, ended by `\n`: from the program on stdout, to it on
stdin. With `"bytes": N` in a message from the program, exactly N raw bytes follow the line.

### From the program

| `type` | Fields (*optional*) | |
|---|---|---|
| `ready` | `protocol` (1), *`tools`* | the first message. `tools`: it has [tools for Claude](#tools-for-claude) |
| `answer` | `id`, `bytes` | to `list_tools` and `call`. The bytes are JSON |
| `title` | `title` | renames the pane |
| `view` | `root` | shows [widgets](#widgets) |
| `image` | `id`, `format`: `png`, `jpeg`; `bytes` | a [picture](#pictures) |
| `canvas` | *`label`* | the program [draws itself](#drawing-it-yourself). The label is for screen readers |
| `frame` | `seq`, `format`: `bgra`, `rgba`, `png`, `jpeg`; `width`, `height`, `bytes` | the whole canvas. Raw formats have 4 bytes per pixel, row by row from the top |
| `offer` | `text`, *`image`* | something for the chat |
| `open_file` | `path`, *`line`* from 1 | the path may be relative to the project |
| `pick_folder` | `id` | asks for a [folder it may read](#what-a-program-cannot-do). The user reads the `id`, so make it a name: "Market data" |
| `copy` | `text` | to the clipboard |
| `log` | `text` | to the program's log |
| `outdated` | | its code was changed, start it again. The Python helper sends this itself |

### To the program

| `type` | Fields | |
|---|---|---|
| `hello` | `protocol`, `app`, `os`: `windows`, `linux`, `macos`; `folder`, `data_dir`, `folders`, `theme` | the first message. `folder` is `null` without a project. `folders`: those the user picked, by the `id` of `pick_folder` |
| `list_tools` | `id` | Claude wants to know the tools |
| `call` | `id`, `name`, `arguments` | Claude calls a tool |
| `theme` | `dark`, `colors`, `font`, `font_size` | when the look changes; the same as in `hello`. Colors are `#rrggbb`: `background`, `foreground`, `muted`, `border`, `primary`, `success`, `warning`, `danger` |
| `size` | `width`, `height`, `scale` | in real pixels |
| `shown`, `hidden` | | whether the pane can be seen |
| `drawn` | `seq`, `shown` | the answer to a `frame` |
| `focus` | `on` | whether the canvas has the keyboard |
| `pointer` | `kind`: `down`, `up`, `move`, `leave`; `x`, `y`, `button`, `clicks`, `mods` | `button` is `left`, `right`, `middle`, `back`, `forward` or `null`. `clicks` is 2 for a double click |
| `wheel` | `x`, `y`, `dx`, `dy`, `mods` | |
| `key` | `key`, `down`, `repeat`, `mods` | `key` is a name like `a`, `enter`, `left` or `f5` |
| `text` | `text` | typed or pasted on the canvas |
| `click` | `id`, `row` for a table only | |
| `toggle` | `id`, `on` | |
| `changed`, `submit` | `id`, `value` | a text, or a number from a slider |
| `point` | `id`, `x`, `y` | a click on a picture |
| `hover` | `id`, `at`: `[x, y]` | without `at` when the mouse left |
| `saved` | `path` (full), `by`: `user`, `agent` | Sennit or the agent wrote a file of the project. What shell commands and other programs write is not told |
| `error` | `text` | a message was not usable. The text says why |
| `bye` | | finish now |

`mods` is `{"ctrl", "shift", "alt", "cmd"}`, each true or false. `cmd` is the Windows key outside macOS.

### When something is wrong

- **Unknown types, fields and widgets** are ignored, so a program can use what a later Sennit adds.
- **Wrong fields, or over a limit:** `error`, a line in the log, and what was shown stays.
- **Not a JSON object**, a line over 1 MB, or more than 64 MB after it: the program is stopped, as nobody knows where
  the next message starts. A stray `print` does this too. The Python helper sends those to the log.
- **Another `protocol`:** the program is stopped, and the pane names both versions.

## Limits

| | |
|---|---|
| A line | 1 MB |
| A view | 2,000 widgets, 16 deep |
| All Markdown in a view | 1,000 lines, 100,000 bytes, lists and quotes 50 deep |
| A table | 5,000 rows |
| A slider | `min` below `max`, `step` above 0 |
| A picture or frame | 1 to 4096 pixels on each side; PNG and JPEG 16 MB |
| An answer to Claude | 64 MB |
| A folder's `id` | 60 characters, at most 10 folders |
| All pictures together | 256 MB, counted as 4 bytes per pixel |

A program that sends faster than Sennit takes it in has to wait. The other way round, once 64 KB wait for a program,
mouse moves, scrolling and sizes are merged. After 60 seconds without reading, the pane says that the program does
not respond; it is not stopped for that. With 4 MB waiting, new messages are lost. So read stdin all the
time, on a thread of its own.

## Other languages

All it takes is lines on stdin and stdout. The counter in JavaScript, for Node:

```js
const send = (message) => process.stdout.write(JSON.stringify(message) + "\n");
let clicks = 0;

function show() {
  send({ type: "view", root: { type: "column", children: [
    { type: "text", text: `Clicked ${clicks} times`, style: "title" },
    { type: "button", id: "more", label: "Click" },
  ] } });
}

require("readline").createInterface({ input: process.stdin }).on("line", (line) => {
  const message = JSON.parse(line);
  if (message.type === "hello") { send({ type: "ready", protocol: 1 }); show(); }
  if (message.type === "click") { clicks += 1; show(); }
  if (message.type === "bye") process.exit(0);
});
```

- Flush stdout after each message. Many languages hold text back when it goes to a pipe.
- On Windows, set stdout to binary before you send bytes. Text mode turns `\n` into `\r\n`.
- Nothing else may write to stdout. Use stderr for your own output.
- Ignore messages and fields you do not know.

## Differences per system

| | Windows | Linux and macOS |
|---|---|---|
| Ends with the app | the program and everything it started | the same, except what leaves its process group on purpose |
| Command | `.cmd` and `.bat` files are found too | the file has to be executable |
| Paths in messages | with `\` | with `/` |

The Flatpak version has no panes, because its sandbox has none of your programs. On macOS the system can block a program that was
downloaded; the pane then says so.
