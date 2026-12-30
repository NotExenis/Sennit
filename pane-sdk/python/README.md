# sennit_pane

Write Python programs that fill a pane in Sennit: text, buttons, sliders, tables and pictures for the user, and tools for the agent. Python 3.9 or newer on Windows, Linux and macOS, and no other packages. Pictures can come straight from matplotlib or Pillow if you have them.

```python
import sennit_pane as pane

rolls = []

@pane.tool
def roll(sides: int = 6) -> int:
    """Rolls a die. The user sees the result in the pane."""
    import random
    rolls.append(random.randint(1, sides))
    show()
    return rolls[-1]

def show():
    pane.show(
        pane.text("Dice", "title"),
        pane.slider("sides", 2, 20, value=6),
        pane.button("Roll", on_click=lambda: roll(pane.value("sides"))),
        pane.table("rolls", ["Roll", "Result"], enumerate(rolls, 1)),
    )

show()
pane.run()
```

## The short way: a script

```python
from sennit_pane import st
import prices  # a module of the project

rate = st.slider("Rate", 0.0, 0.5, 0.1, 0.05)
st.line_chart(prices.by_day(rate), title="Total by day")
st.tests("python -m unittest -v")
```

The script runs from top to bottom, and again when the user changes something or when a file of the project changes. The functions are named as in Streamlit and take the same arguments, but this is not Streamlit: only a part of it is there, and nothing has to be installed. A wrong name tells which ones there are. New are `tests`, `checks`, `load`, `run`, `watch`, `heatmap`, `hist_chart` and `figure`. Charts need matplotlib.

The agent gets two tools without any work: `look`, and `use` to set and click what the user can. Take the long way, as in the rest of this file, for what moves, is drawn with the mouse, or needs tools of its own.

## Put it in Sennit

Copy the folder `sennit_pane` next to your program, or run `pip install` on the folder of this file. Next to the program goes a `pane.toml`:

```toml
name = "dice"
title = "Dice"

[command]
windows = ["python", "./dice.py"]
linux = ["python3", "./dice.py"]
macos = ["python3", "./dice.py"]
```

Write `./dice.py`, not `dice.py`. The program works in the folder of the open project, so `dice.py` would run a file of that project. Only what starts with `./` is looked up next to `pane.toml`.

## What there is

- **Widgets:** `column`, `row`, `scroll`, `text`, `button`, `checkbox`, `input`, `slider`, `select`, `table`, `progress`, `image`, `divider`. `show(...)` replaces everything shown. Call it as often as you like.
- **What the user set** stays while the id does. `value(id)` reads it. A new `value=` in the next `show` changes it, and so does `set(id, value)`. The text of an `input` is always the user's.
- **Pictures:** `picture(id, source)` fills `image(id)`. The source is PNG or JPEG bytes, a figure or a Pillow image. `png(width, height, rgb)` makes one from raw pixels. `figure(height)` is an empty matplotlib figure with the colors and font of Sennit, as wide as the pane. Clicks and hovers arrive in pixels of the picture, from its top left.
- **For the chat:** `offer(text, image=id)` shows a card. Only the user can add it to a message. Works only right after a click, so not from a tool.
- **The project:** `folder()`, `open_file(path, line)`, `@on("saved")`. Opening a file and `copy(text)` work only right after a click.
- **Own files:** `data_dir()`. Two windows can run the same program, so use `with lock():` around changes.
- **Everything else:** `send(message, data)` and `@on(kind)`.

The agent's tool `look` shows it the pane, and what went wrong in clicks, `later` and threads since it last looked.

`print` goes to the program's log. After `run()` returns you have about a second to save, and only a tenth of that when Sennit itself quits.

## Slow work and timers

Your functions run one at a time, on the thread that called `run()`. While one runs, the pane does not react. For long work start a thread. `show`, `picture` and the other functions can be called from it.

`later(function)` gets back to the thread of `run()`, so that your own data is changed in one place only. `later(function, seconds)` is a timer. It runs once; call `later` again at the end of the function to repeat it. Both return a `Future`: `cancel()` stops it, and in another thread `result()` waits for what the function returned.

## Draw the pane yourself

```python
pane.send({"type": "canvas", "label": "A red square"})  # the label is for screen readers

@pane.on("size")
def draw(size):
    w, h = size["width"], size["height"]
    frame = {"type": "frame", "seq": 1, "format": "rgba", "width": w, "height": h}
    pane.send(frame, b"\xff\0\0\xff" * (w * h))
```

`format` is `bgra`, `rgba`, `png` or `jpeg`. A frame is sent once Sennit has answered the one before. Of the frames that come meanwhile only the newest is kept. Each one gets an answer, `@on("drawn")` with its `seq` and whether it was `shown`, so an animation draws its next frame there.

`pointer`, `wheel`, `key` and `text` arrive through `@on`. While your program is busy, mouse moves are merged into the last one and scrolling is added up, but never past a click or a key.

## Tools for the agent

`@tool` offers a function to the agent. The docstring says what it does, the type hints what it takes: `str`, `int`, `float`, `bool`, `list`, `dict`, `Literal`, `Optional`. `Annotated[int, "in days"]` explains one argument. Return text, a picture, a list of both, or anything that fits in JSON. An exception reaches the agent as an error it can react to.

A slow tool gets `@tool(background=True)`. It runs on its own thread, so the pane stays usable, and it may run more than once at the same time:

```python
@pane.tool(background=True)
def train(epochs: int):
    """Trains the network and shows the result."""
    result = slow_training(epochs)
    return pane.later(lambda: show_result(result)).result()
```

`look` is always there. It gives the agent the text and pictures the user sees, or the last frame of a canvas. Your tools can return `look()` too.

Sennit passes the calls through the program's stdin; the program needs no network for them.

## No internet, and which files

The program and all it starts have no network. On Windows it can read only its own folder, the open project and folders the user picked, and write only to `data_dir()`. For a folder elsewhere:

```python
data = pane.folder_of("Market data")       # None until the user picked one
if data is None:
    pane.show(pane.button("Choose folder…", on_click=lambda: pane.pick_folder("Market data")))
```

The program is then started again. In a script with `st`, `st.folder("Market data")` does both.

## Change the program

When you or the agent change its Python files, Sennit starts the program again, after the reply if one is running. A file that is not valid Python yet is waited for. The program begins anew, so keep in `data_dir()` what should stay.

## Test without Sennit

```python
from sennit_pane.testing import Sennit

with Sennit("dice.py") as app:
    app.click("Roll")
    app.wait_for("1 | ")
    print(app.call("roll", sides=20).text)
```

As in the app, `offer`, `open_file`, `pick_folder` and `copy` are refused when the user did nothing in the last second. What was refused is in `app.refused`.

For a canvas, `app.size(width, height)` resizes the pane and `app.frames` holds what was drawn. `Sennit(..., answer_frames=False)` refuses frames; with `None` each waits until `app.drawn()`.

[`examples/heatmap.py`](examples/heatmap.py) is a complete program. The tests of this package run with `python -m unittest` in this folder.
