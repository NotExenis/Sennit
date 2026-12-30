"""The program's side of the messages (`docs/PANES.md`)."""
import base64
import collections
import concurrent.futures
import heapq
import itertools
import json
import os
import pathlib
import sys
import threading
import time
import traceback

from . import _code, _pictures, _stdio, _widgets
from ._lock import Lock
from ._tools import Tool, WrongArgument

PROTOCOL = 1
MAX_LINE = 1024 * 1024
MAX_PICTURE = 16 * 1024 * 1024
MAX_BYTES = 64 * 1024 * 1024
# How often to look whether the code was changed, in seconds.
LOOK = 0.7
OLD = (
    "Note: the code of this program was changed after it started, so this comes from the old version. "
    "Open it again with mcp__sennit-panes__open to load the new one."
)
# How long the program may tidy up after `bye`. Sennit ends it after 2 seconds.
GRACE = 1.5
EVENTS = (
    "theme size shown hidden drawn focus pointer wheel key text click toggle changed submit point "
    "hover saved error"
).split()
# Of these only the newest counts, when several wait. Mouse moves and scrolling: see `_merges`.
NEWEST = ("hover", "changed", "size", "theme")


class Pane:
    def __init__(self):
        self._hello = None
        self._starting = threading.RLock()
        # Held while sending, and while what is shown changes.
        self._lock = threading.RLock()
        self._queue = collections.deque()
        self._waiting = threading.Condition()
        self._ended = False
        self._handlers = {}
        self._size = 760, 1.0
        self._root = None
        self._known = {}
        self._values = {}
        self._pictures = {}
        # The label, while the program draws the pane itself.
        self._canvas = None
        # The newest frame, the number of the one Sennit has not answered, and one that waits.
        self._frame = self._unanswered = self._next_frame = None
        self._timers = []
        self._outdated = False
        # A script notices changed files itself, and runs again.
        self._own_watch = False
        # What went wrong since the agent last looked.
        self._errors = collections.deque(maxlen=3)
        self._count = itertools.count()
        look = Tool(self.look, read_only=True)
        self._tools = {look.name: look}

    # Starting and ending.

    def _start(self):
        """Says hello to Sennit. Happens with the first thing the program does."""
        if self._hello is not None:
            return
        with self._starting:
            if self._hello is not None:
                return
            threading.excepthook = self._thread_failed
            pipes = _stdio.pipes()
            if pipes is None:
                raise SystemExit(
                    "This program fills a pane of Sennit, which has to start it. "
                    "To try it without Sennit, use sennit_pane.testing."
                )
            read, self._out = pipes
            lines = _stdio.lines(read)
            try:
                hello = json.loads(next(lines))
            except (StopIteration, ValueError):
                raise SystemExit("Sennit did not say hello.") from None
            self._write({"type": "ready", "protocol": PROTOCOL, "tools": True})
            self._hello = hello
            threading.Thread(target=self._read, args=(lines,), daemon=True).start()
            if not self._own_watch:
                threading.Thread(target=self._watch, args=(_code.Code(),), daemon=True).start()

    def _watch(self, code):
        while not self._ended:
            time.sleep(LOOK)
            if code.changed():
                self._outdated = True
                self.send({"type": "outdated"})
                return

    def _read(self, lines):
        for line in lines:
            try:
                message = json.loads(line)
                kind = message["type"]
            except (ValueError, KeyError, TypeError):
                _log(f"Not a message: {line[:200]!r}")
                continue
            if kind == "bye":
                break
            if kind == "list_tools":
                # Not `self._tools` itself: the program may be adding to it.
                self._answer(message, {"tools": [t.listed() for t in list(self._tools.values())]})
                continue
            if kind == "call":
                self._call_tool(message)
                continue
            if kind == "drawn":
                self._answered(message.get("seq"))
            self._put(message)
        self._end()

    def _end(self):
        with self._waiting:
            self._ended = True
            self._waiting.notify_all()
        # The program may be busy, and nobody is left to stop it.
        timer = threading.Timer(GRACE, os._exit, (0,))
        timer.daemon = True
        timer.start()

    def run(self):
        """Waits for the user and the agent, and calls the program's functions, one at a time and
        always on this thread. Returns when Sennit ends the program."""
        self._start()
        while True:
            work = self._next()
            if work is None:
                return
            self._guarded(*((work,) if callable(work) else (self._handle, work)))

    def _next(self):
        """Waits for something to do, or None when Sennit ends the program."""
        with self._waiting:
            while not self._ended:
                now = time.monotonic()
                while self._timers and self._timers[0][0] <= now:
                    self._queue.append(heapq.heappop(self._timers)[2])
                if self._queue:
                    return self._queue.popleft()
                left = self._timers[0][0] - now if self._timers else 3600
                self._waiting.wait(min(left, 3600))
        return None

    def _put(self, work):
        with self._waiting:
            if isinstance(work, dict):
                work = self._merged(work)
            self._queue.append(work)
            self._waiting.notify_all()

    def _merged(self, new):
        """Takes out the waiting message that this one replaces. Looks back only to the last one
        that has to stay: a mouse move must not pass a click."""
        same = _merges(new)
        if same:
            for at in range(len(self._queue) - 1, -1, -1):
                old = self._queue[at]
                merges = _merges(old) if isinstance(old, dict) else None
                if merges is None:
                    break
                if merges == same:
                    del self._queue[at]
                    if new["type"] == "wheel":
                        new = {**new, "dx": old["dx"] + new["dx"], "dy": old["dy"] + new["dy"]}
                    break
        return new

    def later(self, function, seconds=0):
        """Calls `function()` on the thread of `run`, once, after this many seconds. Can be called
        from any thread. Returns a `concurrent.futures.Future`: `cancel()` stops it, and
        `result()` waits for what the function returns. Do not wait on the thread of `run`."""
        future = concurrent.futures.Future()

        def work():
            if future.set_running_or_notify_cancel():
                try:
                    future.set_result(function())
                except Exception as e:
                    self._failed()
                    future.set_exception(e)

        if seconds > 0:
            with self._waiting:
                heapq.heappush(self._timers, (time.monotonic() + seconds, next(self._count), work))
                self._waiting.notify_all()
        else:
            self._put(work)
        return future

    # Sending.

    def send(self, message, data=b""):
        """Sends any message of the protocol, also those without a function here.

        A `frame` waits until Sennit has answered the one before. If another one comes meanwhile,
        only the newest is sent; the others are answered with `shown` false."""
        self._start()
        if message["type"] == "frame":
            self._send_frame(message, bytes(data))
            return
        with self._lock:
            self._write(message, data)
            if message["type"] == "canvas":
                self._canvas = message.get("label") or "The program draws this itself."

    def _send_frame(self, message, data):
        _pictures.check_frame(message, len(data))
        _check_size(message, data)
        skipped = None
        with self._lock:
            self._frame = message, data
            if self._unanswered is None:
                self._write(message, data)
                self._unanswered = message["seq"]
            else:
                skipped, self._next_frame = self._next_frame, self._frame
        if skipped:
            self._put({"type": "drawn", "seq": skipped[0]["seq"], "shown": False})

    def _answered(self, seq):
        with self._lock:
            if seq != self._unanswered:
                return
            self._unanswered = None
            if self._next_frame:
                (message, data), self._next_frame = self._next_frame, None
                self._write(message, data)
                self._unanswered = message["seq"]

    def _write(self, message, data=b""):
        if data:
            message = {**message, "bytes": len(data)}
        line = json.dumps(message, allow_nan=False, separators=(",", ":")).encode() + b"\n"
        # Sennit would stop the program for these.
        if len(line) > MAX_LINE:
            raise ValueError(f"a {message['type']} message can have 1 MB, not {len(line):,} bytes")
        _check_size(message, data)
        with self._lock:
            try:
                _stdio.write_all(self._out, line + data)
            except OSError:
                # Sennit is gone. Reading notices it too, and ends the program.
                pass

    def title(self, title):
        """Renames the pane."""
        self.send({"type": "title", "title": str(title)})

    def show(self, *widgets):
        """Shows these widgets, below each other, instead of what was there."""
        self._start()
        whole = _widgets.column(*widgets)
        if len(whole["children"]) == 1:
            whole = whole["children"][0]
        root, known = _widgets.prepare(whole)
        with self._lock:
            values = {}
            for id, (widget, plain) in known.items():
                field = _widgets.VALUE.get(plain["type"])
                if not field:
                    continue
                first = plain[field]
                before = self._known.get(id)
                if before and before[1]["type"] == plain["type"]:
                    if plain["type"] == "input" or self._values[id][0] == first:
                        plain[field] = self._values[id][1]
                values[id] = (first, plain[field])
            self._write({"type": "view", "root": root})
            self._root, self._known, self._values = root, known, values
            self._canvas = None

    def value(self, id, default=None):
        """What the user has set or typed in the widget with this id."""
        with self._lock:
            if id not in self._values:
                return default
            return self._as_given(id, self._values[id][1])

    def set(self, id, value):
        """Changes a checkbox, slider or select from the program. The text of an input is the
        user's."""
        with self._lock:
            if id not in self._values:
                raise KeyError(f"no checkbox, slider or select has the id {id!r}")
            plain = self._known[id][1]
            if plain["type"] == "input":
                raise ValueError("the text of an input belongs to the user")
            self._changed(id, type(self._values[id][1])(value))
            if self._canvas is None:
                self._write({"type": "view", "root": self._root})

    def _changed(self, id, value):
        plain = self._known[id][1]
        plain[_widgets.VALUE[plain["type"]]] = value
        self._values[id] = (self._values[id][0], value)

    def _as_given(self, id, value):
        """Whole numbers for a slider that has only those."""
        whole = getattr(self._known[id][0], "whole", False)
        return int(value) if whole and float(value).is_integer() else value

    def picture(self, id, source):
        """The picture for `image(id)`: PNG or JPEG bytes, a matplotlib figure or a Pillow image."""
        data = _pictures.encode(source)
        self._start()
        with self._lock:
            self._write({"type": "image", "id": str(id), "format": _pictures.kind(data)}, data)
            self._pictures[str(id)] = data

    def figure(self, height=320, width=None):
        """An empty matplotlib figure in the look of Sennit, for `picture`. As wide as the pane if
        no width is given. Heatmaps get its colors too; `pane_diverging` is a map with a middle."""
        from . import _chart

        self._start()
        room, scale = self._size
        return _chart.figure(self._hello["theme"], width or room, height, scale)

    def offer(self, text, image=None):
        """Shows a card with something the user may add to the chat message. `image`: the id of a
        picture to go with it.

        Works only within a second after the user clicked, chose or typed in the pane, or Sennit
        answers with an error. So not from a tool: return the text there instead."""
        message = {"type": "offer", "text": str(text)}
        if image is not None:
            if image != "canvas" and image not in self._pictures:
                raise ValueError(f"there is no picture {image!r}")
            message["image"] = image
        self.send(message)

    def open_file(self, path, line=None):
        """Opens a file of the project, at a line counted from 1. Works only within a second after the
        user did something in the pane, as `offer` does."""
        message = {"type": "open_file", "path": os.fspath(path)}
        if line is not None:
            message["line"] = int(line)
        self.send(message)

    def folder_of(self, name):
        """The folder the user picked for `pick_folder(name)`, or None."""
        self._start()
        picked = self._hello.get("folders", {}).get(name)
        return pathlib.Path(picked) if picked else None

    def pick_folder(self, name):
        """Asks the user for a folder that this program may read, and starts it again with it. Works
        only within a second after the user did something in the pane, as `offer` does."""
        self.send({"type": "pick_folder", "id": str(name)})

    def copy(self, text):
        """Puts text on the clipboard. Works only within a second after the user did something in
        the pane, as `offer` does."""
        self.send({"type": "copy", "text": str(text)})

    # What Sennit said.

    def folder(self):
        """The open project, or None."""
        self._start()
        folder = self._hello.get("folder")
        return pathlib.Path(folder) if folder else None

    def data_dir(self):
        """A folder for the program's own files about this project."""
        self._start()
        folder = pathlib.Path(self._hello["data_dir"])
        folder.mkdir(parents=True, exist_ok=True)
        return folder

    def lock(self, timeout=10):
        """For `with`: keeps other copies of the program out of `data_dir` meanwhile."""
        return Lock(self.data_dir() / ".lock", timeout)

    def theme(self):
        """The look of Sennit: `dark`, `colors`, `font` and `font_size`."""
        self._start()
        return self._hello["theme"]

    def on(self, kind):
        """Decorator for a function that gets every message of this kind, as a dict. For what has
        no function of its own: saved files, the theme, and everything about a canvas."""
        if kind not in EVENTS:
            raise ValueError(f"there is no message {kind!r}, only: {', '.join(EVENTS)}")

        def add(function):
            self._handlers.setdefault(kind, []).append(function)
            return function

        return add

    def _handle(self, message):
        kind, id = message["type"], message.get("id")
        if kind == "theme":
            self._hello["theme"] = {k: v for k, v in message.items() if k != "type"}
        elif kind == "size":
            scale = message["scale"] or 1.0
            self._size = max(message["width"] / scale - 24, 240), scale
        elif kind == "error":
            _log(f"Sennit: {message.get('text')}")
        for function in self._handlers.get(kind, ()):
            self._guarded(function, message)
        with self._lock:
            if id is None or id not in self._known:
                return
            on, call = self._known[id][0].on, None
            if kind == "click":
                call = "click", *([message["row"]] if message.get("row") is not None else [])
            elif kind == "point":
                call = "click", message["x"], message["y"]
            elif kind == "hover":
                call = "hover", *(message.get("at") or (None, None))
            elif kind in ("toggle", "changed", "submit") and id in self._values:
                value = message["on"] if kind == "toggle" else message["value"]
                before = self._values[id][1]
                self._changed(id, value)
                value = self._as_given(id, value)
                call = "submit" if kind == "submit" else "change", value
                if self._known[id][1]["type"] == "select":
                    call = ("change", value) if value != before else None
        if call and call[0] in on:
            on[call[0]](*call[1:])

    # Tools for the agent.

    def tool(self, function=None, *, background=False):
        """Decorator: the agent may call this function. It reads the docstring to know what it
        does. Type hints say what it takes; Annotated[int, "days"] explains one argument.

        It can return text, a picture, anything that fits in JSON, or a list of texts and pictures.

        `@tool(background=True)` is for slow ones: it runs on a thread of its own, also several
        times at once, and the pane stays usable. `later(...)` gets back to the thread of `run`."""

        def add(function):
            tool = Tool(function, background=background)
            self._tools[tool.name] = tool
            return function

        return add(function) if function else add

    def _guarded(self, function, *args):
        try:
            function(*args)
        except Exception:
            self._failed()

    def _failed(self):
        """Nobody waits for the function that failed: for the log, and for the next `look`."""
        self._errors.append(traceback.format_exc(limit=-3).strip())
        traceback.print_exc()

    def _thread_failed(self, args):
        if args.exc_type is not SystemExit:
            text = traceback.format_exception(args.exc_type, args.exc_value, args.exc_traceback, limit=-3)
            self._errors.append("".join(text).strip())
        threading.__excepthook__(args)

    def look(self):
        """Shows what the user sees in the pane: the text of everything, and the pictures. Also what
        went wrong in the program since the last time."""
        errors = [self._errors.popleft() for _ in range(len(self._errors))]
        return self._shown() + [f"This went wrong in the program:\n{e}" for e in errors]

    def _shown(self):
        with self._lock:
            label, frame = self._canvas, self._frame
        if label is not None:
            return [label, _pictures.of_frame(*frame)] if frame else [label, "Nothing is drawn yet."]
        with self._lock:
            if self._root is None:
                return ["The pane is empty."]
            shown = [i for i, (_, w) in self._known.items() if w["type"] == "image"]
            pictures = [self._pictures[i] for i in shown if i in self._pictures]
            return [_widgets.describe(self._root), *pictures]

    def _call_tool(self, message):
        tool = self._tools.get(message["name"])
        if tool is None:
            self._answer(message, {"error": f"There is no tool {message['name']!r}."})
            return

        def work():
            result = _result(tool, message["arguments"])
            if self._outdated:
                result["content"].append({"type": "text", "text": OLD})
            self._answer(message, result)

        # `look` works also while the program is busy.
        if tool.background or tool.function == self.look:
            threading.Thread(target=work, daemon=True).start()
        else:
            self._put(work)

    def _answer(self, question, answer):
        data = json.dumps(answer, separators=(",", ":")).encode()
        if len(data) > MAX_BYTES:
            data = b'{"error":"The answer is larger than 64 MB."}'
        self._write({"type": "answer", "id": question["id"]}, data)


def _merges(message):
    """What a waiting message has to have in common with a new one that replaces it, or None if it
    always stays."""
    kind = message["type"]
    if kind in NEWEST:
        return kind, message.get("id")
    if kind == "pointer" and message.get("kind") == "move":
        return (kind,)
    if kind == "wheel":
        return kind, tuple(sorted((message.get("mods") or {}).items()))
    return None


def _check_size(message, data):
    """Sennit would refuse more, or stop the program."""
    large = message["type"] == "answer" or message.get("format") in ("bgra", "rgba")
    most = MAX_BYTES if large else MAX_PICTURE
    if len(data) > most:
        raise ValueError(f"a {message['type']} can have {most >> 20} MB, not {len(data):,} bytes")


def _result(tool, arguments):
    """Calls a tool. What goes wrong is for the agent to read."""
    try:
        return {"content": _content(tool.call(arguments)), "isError": False}
    except WrongArgument as e:
        error = str(e)
    except Exception as e:
        traceback.print_exc()
        error = f"{type(e).__name__}: {e}"
    return {"content": [{"type": "text", "text": error}], "isError": True}


def _content(value):
    if value and isinstance(value, (list, tuple)):
        if any(map(_pictures.is_picture, value)) or all(isinstance(v, str) for v in value):
            return [part for v in value for part in _content(v)]
    if _pictures.is_picture(value):
        data = _pictures.encode(value)
        kind = f"image/{_pictures.kind(data)}"
        return [{"type": "image", "data": base64.b64encode(data).decode(), "mimeType": kind}]
    if value is None:
        value = "Done."
    text = value if isinstance(value, str) else json.dumps(value, ensure_ascii=False)
    return [{"type": "text", "text": text}]


def _log(text):
    print(text, file=sys.stderr, flush=True)
