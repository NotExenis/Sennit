# Programs that draw or move by themselves

One Python file, using only the module `sennit_pane`, which comes with it. The packages of the user may be missing: check before you use one, and do not install any without asking. The program works in the folder of the project, without network and with few files and commands, as `guide` says. After `create`, change its `main.py` and call `open` with `restart`.

```python
import subprocess, threading
import sennit_pane as pane

cases = []          # what is shown: (name, state, detail)
busy = False

def show():
    marks = {"passed": "✓ passed", "failed": "✗ failed", "running": "… running", "waiting": "· not run"}
    order = ["failed", "running", "waiting", "passed"]
    rows = [(marks[s], n, d) for n, s, d in sorted(cases, key=lambda c: order.index(c[1]))]
    pane.show(
        pane.text("What this answers, in a few words", "title"),
        pane.text(f"{len(cases)} cases", "muted"),
        pane.button("Run again", on_click=start, disabled=busy),
        pane.table("cases", ["", "Case", "Why"], rows),
    )

def work():
    """The slow part, on a thread of its own. Changes what is shown only through `later`."""
    done = subprocess.run(["some", "command"], capture_output=True, text=True)
    pane.later(lambda: finish(done)).result()

def finish(done):
    global busy
    busy = False
    cases[:] = []   # read from `done`
    show()

def start():
    global busy
    if not busy:
        busy = True
        show()
        threading.Thread(target=work, daemon=True).start()

@pane.tool(background=True)
def run() -> str:
    """Runs it again and waits for the result."""
    pane.later(start).result()
    while busy:
        threading.Event().wait(0.1)
    return "2 failed: ..."

show()
start()
pane.run()
```

- Widgets: `text(text, style)` with title, body, muted, code or markdown, `button(label, on_click)`, `checkbox(label, on, on_change)`, `input(id, value, placeholder, on_change, on_submit)`, `slider(id, min, max, value, step, on_change, on_submit)`, `select(id, options, value, on_change)`, `table(id, columns, rows, on_click)` (a cell that starts with ✓ is green, with ✗ red), `progress(0 to 1)`, `image(id, on_click, on_hover)`, `divider()`, and `row(...)`, `column(...)`, `scroll(...)` around them. `show(...)` replaces everything; `value(id)` reads what the user set. Sliders: calculate in `on_submit`, not at every step.
- Pictures: `picture(id, source)` fills `image(id)`, with PNG or JPEG bytes, a matplotlib figure, a Pillow image, or `png(width, height, rgb_bytes)`. The pane is about 500 to 900 pixels wide.
- Charts: `fig = figure(height)` is a matplotlib figure as wide as the pane, already in the colors and font of the app; then `ax = fig.subplots()` and so on (not `pyplot`). Leave its background, text and grid as they are. The first line or bar color is that of the app: use it for what matters and gray (`theme()["colors"]["muted"]`) for what it is compared with. Two maps come with it: the usual one from low to high, and `cmap="pane_diverging"` for worse and better than a middle. Say in the title what is seen, name lines at their end or in a legend, and look whether a label covers something.
- `@tool` lets you call a function; its docstring and type hints tell you how. Anything slow needs `background=True`. Return short text, a picture, or a list of both, and plain Python numbers. `look` is always there.
- `offer(text, image=id)`, only right after a click, lets the user put something into the chat.
- Heavy work belongs after the first `show()`, or the pane stays empty. What has to survive a restart goes in `data_dir()`.
- `sys.executable` is the Python of the pane. The tests of a project run with the project's own command.
- What you run in the shell does not show up by itself: run it from the program.
