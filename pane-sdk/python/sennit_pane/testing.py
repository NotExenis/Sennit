"""A stand-in for Sennit, to test a pane program without the app.

    from sennit_pane.testing import Sennit

    with Sennit("heatmap.py") as app:
        app.wait_for("Best result")
        app.click("Run")
        app.hover("map", 120, 80)
        print(app.call("run_backtest", fast=5, slow=40).text)

It is stricter than Sennit: a message Sennit would ignore or refuse makes the test fail.
"""
import base64
import collections
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import threading
import time

from . import _pictures, _stdio, _widgets
from ._pane import MAX_BYTES, MAX_LINE, MAX_PICTURE, PROTOCOL

# This process is the test, not a pane program.
_stdio.give_back()

Answer = collections.namedtuple("Answer", "text pictures is_error")

_number = (int, float)
# What a message or widget has to have, and what it may have. As in `crates/panes/src/messages.rs`.
_MESSAGES = {
    "ready": ({"protocol": int}, {"tools": bool}),
    "answer": ({"id": int}, {}),
    "title": ({"title": str}, {}),
    "view": ({"root": dict}, {}),
    "image": ({"id": str, "format": str}, {}),
    "canvas": ({}, {"label": str}),
    "frame": ({"seq": int, "format": str, "width": int, "height": int}, {}),
    "offer": ({"text": str}, {"image": str}),
    "open_file": ({"path": str}, {"line": int}),
    "pick_folder": ({"id": str}, {}),
    "copy": ({"text": str}, {}),
    "log": ({"text": str}, {}),
    "outdated": ({}, {}),
}
_WIDGETS = {
    "column": ({"children": list}, {}),
    "row": ({"children": list}, {}),
    "scroll": ({"children": list}, {}),
    "text": ({"text": str}, {"style": str}),
    "button": ({"id": str, "label": str}, {"disabled": bool}),
    "checkbox": ({"id": str, "label": str}, {"on": bool, "disabled": bool}),
    "input": ({"id": str}, {"value": str, "placeholder": str}),
    "slider": ({"id": str, "min": _number, "max": _number, "step": _number, "value": _number}, {}),
    "select": ({"id": str, "options": list}, {"value": str}),
    "table": ({"id": str, "columns": list, "rows": list}, {}),
    "progress": ({"value": _number}, {}),
    "image": ({"id": str}, {"hover": bool}),
    "divider": ({}, {}),
}


# Sennit takes an offer, a file to open or a text to copy only this long after the user did
# something, in seconds.
_AFTER_INPUT = 1
_ONLY_AFTER_INPUT = ("offer", "open_file", "pick_folder", "copy")


def _is_input(m):
    """Whether a message to the program means that the user did something. A choice in a select
    does too, but its `changed` looks like that of an input."""
    kind = m["type"]
    if kind == "pointer":
        return m.get("kind") in ("down", "up")
    if kind == "key":
        return bool(m.get("down"))
    return kind in ("click", "toggle", "submit", "point", "text")


class Sennit:
    """Starts a program and plays the app. `program`: a Python file, or a command as a list.

    `answer_frames`: whether a frame of a canvas counts as shown. True: at once. False: it is
    refused, as for a hidden pane. None: it waits until the test calls `drawn`. The attribute of
    the same name changes it later.

    `folders`: those the user picked, by the names the program gave them.

    `offered`, `opened`, `asked_folders` and `copied` hold what the program did right after the user did something.
    At any other time Sennit refuses that, and the message goes to `refused`."""

    def __init__(
        self,
        program,
        folder=None,
        data_dir=None,
        folders=None,
        timeout=10,
        answer_frames=True,
    ):
        self.answer_frames = answer_frames
        self.canvas = None
        self._unanswered = None
        self.timeout = timeout
        self.title = None
        self.root = None
        self.pictures = {}
        self.offered = None
        self.opened = []
        self.asked_folders = []
        self.copied = None
        self.refused = []
        self._last_input = None
        self.frames = []
        self.log = []
        self.outdated = False  # whether the program said that its code was changed
        self._tools = False
        self._answers = {}
        self._asked = 0
        self._ready = False
        self._problem = None
        self._ended = False
        self._news = threading.Condition()
        self._scratch = None
        if data_dir is None:
            self._scratch = tempfile.TemporaryDirectory()
            data_dir = self._scratch.name
        command = program
        if isinstance(program, (str, os.PathLike)):
            command = [sys.executable, os.path.abspath(program)]
        here = str(pathlib.Path(__file__).resolve().parent.parent)
        paths = [here, *filter(None, [os.environ.get("PYTHONPATH")])]
        self.process = subprocess.Popen(
            command,
            cwd=folder,
            env={**os.environ, "PYTHONPATH": os.pathsep.join(paths)},
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self._threads = [threading.Thread(target=t, daemon=True) for t in (self._read, self._read_log)]
        for thread in self._threads:
            thread.start()
        self.send(
            type="hello",
            protocol=PROTOCOL,
            app="Sennit test",
            os={"win32": "windows", "darwin": "macos"}.get(sys.platform, "linux"),
            folder=str(folder) if folder else None,
            data_dir=str(data_dir),
            folders={name: str(path) for name, path in (folders or {}).items()},
            theme={"dark": True, "colors": {}, "font": "", "font_size": 14.0},
        )

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        """Ends the program as Sennit does, and returns its exit code."""
        if self.process.poll() is None:
            self.send(type="bye")
        try:
            self.process.stdin.close()
        except OSError:
            pass
        try:
            self.process.wait(2)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        for thread in self._threads:
            thread.join(2)
        self.process.stdout.close()
        self.process.stderr.close()
        if self._scratch:
            self._scratch.cleanup()
        return self.process.returncode

    # What the program sent.

    def _read(self):
        out = self.process.stdout
        try:
            while True:
                line = out.readline(MAX_LINE + 1)
                if not line:
                    break
                assert len(line) <= MAX_LINE, "a line is longer than 1 MB"
                try:
                    message = json.loads(line)
                    count = message.get("bytes", 0)
                except (ValueError, AttributeError):
                    raise AssertionError(f"not a message: {line[:200]!r}") from None
                data = out.read(count)
                assert len(data) == count, "the program ended in the middle of a message"
                with self._news:
                    self._take(message, data)
                    self._news.notify_all()
        except (AssertionError, ValueError) as e:
            with self._news:
                self._problem = str(e)
                self._news.notify_all()
            # Reading on, so that the program does not have to wait.
            while out.read(65536):
                pass
        with self._news:
            self._ended = True
            self._news.notify_all()

    def _read_log(self):
        for line in self.process.stderr:
            with self._news:
                self.log.append(line.decode("utf-8", "replace").rstrip())
                self._news.notify_all()

    def _take(self, m, data):
        _check(m, _MESSAGES, ("bytes",))
        kind = m["type"]
        after_input = (
            self._last_input is not None and time.monotonic() - self._last_input < _AFTER_INPUT
        )
        assert self._ready != (kind == "ready"), "`ready` has to be the first message, once"
        if kind == "ready":
            assert m["protocol"] == PROTOCOL, f"protocol {m['protocol']}"
            self._ready, self._tools = True, m.get("tools", False)
        if kind == "offer":
            image = m.get("image")
            assert image in (None, "canvas") or image in self.pictures, f"no picture {image}"
        if kind == "title":
            self.title = m["title"]
        elif kind in _ONLY_AFTER_INPUT and not after_input:
            self.refused.append(m)
            self.send(type="error", text="This works only right after the user clicked in the pane.")
        elif kind == "view":
            _check_widgets(m["root"])
            self.root, self.canvas = m["root"], None
        elif kind == "image":
            assert len(data) <= MAX_PICTURE, f"the picture {m['id']} is larger than 16 MB"
            assert _pictures.kind(data) == m["format"], f"the picture {m['id']} is no {m['format']}"
            self.pictures[m["id"]] = data
        elif kind == "canvas":
            self.root, self.canvas = None, m.get("label", "")
        elif kind == "frame":
            assert self.canvas is not None, "a frame without a canvas"
            assert self._unanswered is None, "a frame before the last one was answered"
            _pictures.check_frame(m, len(data))
            assert max(m["width"], m["height"]) <= 4096, "a frame has at most 4096 pixels on a side"
            self.frames.append((m, data))
            self._unanswered = m["seq"]
            if self.answer_frames is not None:
                self._answer(self.answer_frames)
        elif kind == "answer":
            assert len(data) <= MAX_BYTES, "an answer is larger than 64 MB"
            assert m["id"] in self._answers, f"nobody asked {m['id']}"
            self._answers[m["id"]] = json.loads(data)
        elif kind == "offer":
            self.offered = m
        elif kind == "open_file":
            self.opened.append((m["path"], m.get("line")))
        elif kind == "pick_folder":
            self.asked_folders.append(m["id"])
        elif kind == "copy":
            self.copied = m["text"]
        elif kind == "outdated":
            self.outdated = True
        elif kind == "log":
            self.log.append(m["text"])

    def _answer(self, shown):
        seq, self._unanswered = self._unanswered, None
        self.send(type="drawn", seq=seq, shown=shown)

    def drawn(self, shown=True):
        """Answers the frame that waits, with `answer_frames=None`. Waits for one."""
        self.wait_for(lambda: self._unanswered is not None)
        with self._news:
            self._answer(shown)

    def _fail(self, text):
        time.sleep(0.1)  # for the last lines of the log
        raise AssertionError("\n".join([text, "Shown:", self.text(), "Log:", *self.log[-20:]]))

    def text(self):
        """Everything shown, as text. Of a canvas, its label."""
        if self.canvas is not None:
            return self.canvas
        return _widgets.describe(self.root) if self.root else ""

    def wait_for(self, what, timeout=None):
        """Waits until this text is shown, or until this function returns something true, which is
        returned."""
        until = time.monotonic() + (timeout or self.timeout)
        with self._news:
            while True:
                found = what() if callable(what) else what in self.text()
                if found and not self._problem:
                    return found
                left = until - time.monotonic()
                if self._problem or self._ended or left <= 0:
                    break
                self._news.wait(left)
        self._fail(self._problem or ("The program ended." if self._ended else f"Never came: {what}"))

    def find(self, id):
        """The widget with this id or label, as a dict. Waits for it."""

        def look(w):
            if id in (w.get("id"), w.get("label")):
                return w
            return next(filter(None, map(look, w.get("children", ()))), None)

        try:
            return self.wait_for(lambda: self.root and look(self.root))
        except AssertionError as e:
            raise AssertionError(f"No widget {id!r}. {e}") from None

    # What the user does.

    def send(self, **message):
        """Sends any message, for example `send(type="saved", path="a.py", by="agent")`."""
        if _is_input(message):
            self._last_input = time.monotonic()
        try:
            self.process.stdin.write(json.dumps(message).encode() + b"\n")
            self.process.stdin.flush()
        except OSError:
            pass  # It ended. Whoever waits for something will notice.

    def size(self, width, height, scale=1.0):
        """Resizes the pane, in real pixels."""
        self.send(type="size", width=width, height=height, scale=scale)

    def _use(self, id, *kinds):
        w = self.find(id)
        assert w["type"] in kinds, f"{id!r} is a {w['type']}"
        assert not w.get("disabled"), f"{id!r} is disabled"
        return w

    def click(self, id, row=None):
        """Clicks a button, or a row of a table."""
        w = self._use(id, "button" if row is None else "table")
        self.send(type="click", id=w["id"], **({} if row is None else {"row": row}))

    def toggle(self, id):
        w = self._use(id, "checkbox")
        w["on"] = not w.get("on", False)
        self.send(type="toggle", id=w["id"], on=w["on"])

    def change(self, id, value):
        """Typing in an input, or a slider that is still held."""
        w = self._use(id, "input", "slider")
        w["value"] = value
        self.send(type="changed", id=w["id"], value=value)

    def submit(self, id, value):
        """Enter in an input, letting go of a slider, or choosing in a select."""
        w = self._use(id, "input", "slider", "select")
        w["value"] = value
        if w["type"] == "select":
            assert value in w["options"], f"{id!r} has no option {value!r}"
            self._last_input = time.monotonic()
            self.send(type="changed", id=w["id"], value=value)
        else:
            self.send(type="submit", id=w["id"], value=value)

    def point(self, id, x, y):
        """Clicks a picture, in its own pixels."""
        self.send(type="point", id=self._use(id, "image")["id"], x=x, y=y)

    def hover(self, id, x=None, y=None):
        """Moves the mouse over a picture, or away from it."""
        w = self._use(id, "image")
        assert w.get("hover"), f"the picture {id!r} did not ask for the mouse"
        self.send(type="hover", id=w["id"], **({} if x is None else {"at": [x, y]}))

    # What the agent does.

    def _ask(self, **message):
        self.wait_for(lambda: self._ready)
        assert self._tools, "the program has no tools"
        with self._news:
            self._asked += 1
            id = self._asked
            self._answers[id] = None
        self.send(id=id, **message)
        answer = self.wait_for(lambda: self._answers[id], 60)
        assert "error" not in answer, answer["error"]
        return answer

    def tools(self):
        """The tools, by name."""
        return {t["name"]: t for t in self._ask(type="list_tools")["tools"]}

    def call(self, name, **arguments):
        """Calls a tool. Returns its text, its pictures as bytes, and whether it failed."""
        answer = self._ask(type="call", name=name, arguments=arguments)
        content = answer["content"]
        return Answer(
            "\n".join(c["text"] for c in content if c["type"] == "text"),
            [base64.b64decode(c["data"]) for c in content if c["type"] == "image"],
            answer["isError"],
        )


def _check(m, kinds, also=()):
    kind = m.get("type")
    assert kind in kinds, f"unknown type {kind!r}"
    needed, optional = kinds[kind]
    for name in needed:
        assert name in m, f"{kind} without {name}"
    for name, value in m.items():
        if name == "type" or name in also:
            continue
        wanted = needed.get(name) or optional.get(name)
        assert wanted, f"{kind} has no field {name}"
        right = isinstance(value, wanted) and (wanted is bool or not isinstance(value, bool))
        assert right, f"{kind}: {name} cannot be {value!r}"


def _check_widgets(root):
    ids, count = set(), 0

    def check(w, depth):
        nonlocal count
        count += 1
        assert count <= 2000, "more than 2,000 widgets"
        assert depth <= 16, "widgets nested deeper than 16"
        assert isinstance(w, dict), f"not a widget: {w!r}"
        _check(w, _WIDGETS)
        assert w.get("style", "body") in _widgets.STYLES, f"no such style: {w.get('style')}"
        if "id" in w:
            assert _widgets.good_id(w["id"]), f"an id has 1 to 200 bytes, not {w['id']!r}"
            assert w["id"] not in ids, f"two widgets have the id {w['id']!r}"
            ids.add(w["id"])
        if w["type"] == "slider":
            assert w["min"] < w["max"] and w["step"] > 0, f"{w['id']}: min < max and step > 0"
        texts = [*w.get("options", ()), *w.get("columns", ())]
        for r in w.get("rows", ()):
            texts += r
        assert all(isinstance(t, str) for t in texts), f"{w.get('id')}: only text goes in there"
        assert len(w.get("rows", ())) <= 5000, f"{w['id']}: more than 5,000 rows"
        for child in w.get("children", ()):
            check(child, depth + 1)

    check(root, 1)
