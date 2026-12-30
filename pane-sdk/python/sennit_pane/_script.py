"""Programs that are plain scripts: `from sennit_pane import st`.

The script runs from top to bottom, and again after every change by the user, the agent or on disk.
The names are those of Streamlit, so that nobody has to learn them."""
import copy
import functools
import hashlib
import importlib.util
import io
import os
import pickle
import subprocess
import sys
import threading
import time
import traceback
import types

from . import _pictures, _widgets, _testlog

LOOK = 0.5  # how often to look for changed files, in seconds
PATIENCE = 0.4  # how long a run may take before the pane says so
ANSWER = 45  # how long a tool waits for a run
MOST_ROWS = 5000
MOST_FILES = 20000
# What is code, and where nobody writes any.
CODE = tuple(
    ".py .pyi .rs .go .js .jsx .mjs .cjs .ts .tsx .vue .svelte .c .h .cc .cpp .hpp .cs .java .kt .swift .rb .php .lua .ex .exs .sql .toml".split()
)
PACKAGES = {"node_modules", "venv", ".venv", "site-packages", "__pycache__"}
BUILT = {"target", "build", "dist"}
RUNNING = "… running. What is below may be from before."


class Stop(BaseException):
    """Ends a run: a newer one waits, or the script said so."""


class State(dict):
    __getattr__ = dict.__getitem__
    __setattr__ = dict.__setitem__


class Box:
    """A place that is filled from top to bottom. `with box:` puts what follows in it."""

    def __init__(self, app, kind="column", only_last=False):
        self._app, self._kind, self._only_last, self._items = app, kind, only_last, []

    def __enter__(self):
        self._app.boxes.append(self)
        return self

    def __exit__(self, *_):
        self._app.boxes.remove(self)

    def __getattr__(self, name):
        if name.startswith("_"):
            raise AttributeError(name)
        make = getattr(self._app.api, name)

        def inside(*args, **more):
            with self:
                return make(*args, **more)

        return inside if callable(make) else make

    def _add(self, item):
        if self._only_last:
            self._items.clear()
        self._items.append(item)

    def _widget(self):
        children = [i._widget() if isinstance(i, Box) else i for i in self._items]
        return getattr(_widgets, self._kind)(*children)


class App:
    def __init__(self, pane, path):
        self.pane, self.path = pane, path
        self.state = State()
        self.api = Api(self)
        self.values = {}  # id: (what the script gave, what it is now)
        self.clicked = {}  # id: what was clicked since the last run
        self.picked = {}  # id: the row, picture or place that is chosen
        self.choices = {}  # id: what each row or picture is known by
        self.cache = {}
        self.files = {}  # path: what it was like when it was read
        self.written = set()  # files the program writes itself
        self.project = False  # whether all code of the project counts, as a command uses it
        self.command = 0, 0  # when the last one began and ended
        self.by_command = {}  # path: how often in a row a command changed it
        self.sent = {}
        self.boxes, self.shown = [], []
        self.wanted, self.done = 1, 0
        self.error = ""
        self.told = set()  # the lines the agent has seen
        self.news = threading.Condition()

    def start(self):
        sys.dont_write_bytecode = True
        if os.getcwd() not in sys.path:
            sys.path.insert(1, os.getcwd())
        self.watch(self.path)
        sys.addaudithook(self.opened)
        self.pane._tools.pop("look")
        self.pane.tool(background=True)(self.look)
        self.pane.tool(background=True)(self.use)
        self.pane._own_watch = True
        self.pane._start()
        self.pane.on("theme")(lambda _: self.again())
        for work in (self.work, self.look_at_files):
            threading.Thread(target=work, daemon=True).start()
        self.pane.run()

    # Running.

    def again(self):
        with self.news:
            self.wanted += 1
            self.news.notify_all()

    def work(self):
        while True:
            with self.news:
                self.news.wait_for(lambda: self.wanted > self.done)
                number = self.wanted
            try:
                self.once(number)
            except Exception:  # Not the script's: that one is shown.
                self.pane._failed()
            with self.news:
                self.done = number
                self.news.notify_all()

    def once(self, number):
        self.number, self.began, self.drawn = number, time.monotonic(), 0
        self.ids, self.pictures = {}, 0
        self.now, self.clicked = self.clicked, {}
        self.root = Box(self)
        self.boxes = [self.root]
        self.error, stopped = "", False
        try:
            with open(self.path, encoding="utf-8") as file:
                source = file.read()
            if "matplotlib" in source:
                self.chart()
            code = compile(source, self.path, "exec")
            exec(code, {"__name__": "__main__", "__file__": self.path, "__builtins__": __builtins__})
        except Stop:
            stopped = self.wanted > number
        except SystemExit:
            pass
        except Exception as e:
            self.error = self.explain(e)
            self.boxes = [self.root]
            self.root._add(_widgets.text("✗ The program of this pane failed here:\n" + self.error, "code"))
        self.remember_modules()
        if "matplotlib.pyplot" in sys.modules:
            sys.modules["matplotlib.pyplot"].close("all")
        if not stopped:
            self.shown = list(self.root._items)
            self.draw(self.shown)

    def explain(self, e):
        """Only the lines of the user's own files."""
        inside = os.path.dirname(os.path.abspath(__file__))
        frames = [f for f in traceback.extract_tb(e.__traceback__) if not f.filename.startswith(inside)]
        return "".join(traceback.format_list(frames[-4:]) + traceback.format_exception_only(type(e), e)).strip()

    def draw(self, items, running=False):
        first = [_widgets.text(RUNNING, "muted")] if running else []
        parts = [i._widget() if isinstance(i, Box) else i for i in items]
        self.pane.show(_widgets.scroll(*first, *parts))

    def check(self):
        """At every call: makes room for a newer run, and shows how far a slow one is."""
        if self.wanted > self.number:
            raise Stop
        now = time.monotonic()
        if now - self.began > PATIENCE and now - self.drawn > PATIENCE:
            self.drawn = now
            new = self.root._items
            self.draw(new + self.shown[len(new) :], running=True)

    def add(self, item):
        self.boxes[-1]._add(item)
        self.check()
        return item

    # Files.

    def watch(self, path):
        path = os.path.abspath(path)
        self.files.setdefault(path, _stamp(path))
        if os.path.isdir(path):
            for one in _files(path):
                self.files.setdefault(one, _stamp(one))

    def opened(self, event, args):
        """Python calls this for everything it does. A file of the project that is read is watched."""
        if event != "open" or not isinstance(args[0], (str, os.PathLike)):
            return
        path = os.path.abspath(args[0])
        if not self.ours(path):
            return
        if (args[2] or 0) & (os.O_WRONLY | os.O_RDWR | os.O_APPEND | os.O_CREAT):
            # Watching it would run the program again and again.
            self.written.add(path)
            self.files.pop(path, None)
        elif path not in self.written:
            now, (began, ended) = _stamp(path), self.command
            # What a command has just made is not a change.
            if path not in self.files or (now and began <= now[0] <= ended):
                self.files[path] = now

    def ours(self, path):
        """Whether it belongs to the project, and not to this program or a package."""
        here = os.getcwd()
        if not path.startswith(here + os.sep) or path.startswith(os.path.dirname(self.path) + os.sep):
            return False
        return not any(part in PACKAGES for part in path[len(here) + 1 :].split(os.sep)[:-1])

    def remember_modules(self):
        for module in self.own_modules():
            self.watch(module.__file__)

    def own_modules(self):
        """The modules of the project."""
        files = [(m, getattr(m, "__file__", None)) for n, m in list(sys.modules.items()) if n != "__main__"]
        return [m for m, path in files if isinstance(path, str) and self.ours(os.path.abspath(path))]

    def code(self):
        return [p for p in _files(os.getcwd()) if p.endswith(CODE) and self.ours(p)] if self.project else []

    def look_at_files(self):
        before = None
        while True:
            began = time.monotonic()
            for path in self.code():
                if path not in self.files:
                    self.files[path] = None  # a new one
            now = {p: _stamp(p) for p in list(self.files)}
            different = [p for p in now if now[p] != self.files.get(p, now[p])]
            # Only when nobody is writing any more, and not what a command makes for the script to read.
            still = now == before and time.time_ns() > self.command[1] + 1e9
            if different and still and not self.only_the_command(different, now):
                self.fresh()
            before = now
            time.sleep(max(LOOK, 10 * (time.monotonic() - began)))

    def only_the_command(self, different, now):
        """A command that changes files at every run would never come to an end."""
        began, ended = self.command
        for path in different:
            inside = now[path] is None or began <= now[path][0] <= ended
            self.by_command[path] = self.by_command.get(path, 0) + 1 if inside else 0
        if any(self.by_command[p] < 3 for p in different):
            return False
        for path in different:
            self.files[path] = now[path]
        return True

    def fresh(self):
        """Forgets everything that may have come from changed files."""
        self.files = {p: _stamp(p) for p in list(self.files)}
        for module in self.own_modules():
            sys.modules.pop(module.__name__, None)
        self.cache.clear()
        self.again()

    # What the user can change.

    def id(self, label, key):
        name = _widgets._short(str(key if key is not None else label)) or "unnamed"
        self.ids[name] = n = self.ids.get(name, 0) + 1
        return name if n == 1 else f"{name} {n}"

    def value(self, id, given):
        if id not in self.values or self.values[id][0] != given:
            self.values[id] = given, given
        self.state[id] = self.values[id][1]
        return self.values[id][1]

    def set(self, id, value):
        self.values[id] = self.values.get(id, (None,))[0], value

    def changed(self, id, call=None):
        def on(value):
            self.set(id, value)
            self.state[id] = value
            if call:
                call()
            self.again()

        return on

    def click(self, id, what=True, call=None):
        self.clicked[id] = what
        if call:
            call()
        self.again()

    def pick(self, id, what):
        self.picked[id] = None if self.picked.get(id) == what else what
        self.again()

    def chosen(self, id, names):
        """The number of the chosen one, which may be at another place now, or gone."""
        self.choices[id] = names
        return names.index(self.picked[id]) if self.picked.get(id) in names else None

    # For the agent.

    def settle(self):
        with self.news:
            return self.news.wait_for(lambda: self.done >= self.wanted, ANSWER)

    def look(self, pictures: bool = False) -> list:
        """What the user sees in the pane now, as text. Waits until it is up to date. With `pictures`
        also its charts and images, for what has to be judged by eye."""
        ready = self.settle()
        text, *rest = self.pane.look()
        lines = _short_lines(text)
        self.told = set(lines)
        return ["\n".join(lines), *self.rest(rest, pictures, ready)]

    def rest(self, shown, pictures, ready):
        images = [s for s in shown if not isinstance(s, str)] if pictures else []
        return [
            *(images if len(images) <= 3 else _sheet(images)),
            *(s for s in shown if isinstance(s, str)),
            *([] if ready else ["It is still running. Look again later."]),
        ]

    def use(self, values: dict = {}, click: str = "", row: int = -1, pictures: bool = False) -> list:
        """Does what the user can do, and tells which lines are new since you last looked. `values`:
        what to set, as {"label": value}. `click`: a button, or with `row` (from 0) a table or a set
        of pictures: their `key`, or else table, checks, tests or images. `click` "rerun" runs
        everything again."""
        if not self.settle():
            return ["It is still running. Try again later."]
        known = self.pane._known
        for id, value in values.items():
            if id not in self.values or id not in known:
                raise ValueError(f"there is no {id!r}. There is: {', '.join(self.values) or 'nothing to set'}")
            options = known[id][1].get("options")
            if options and str(value) not in options:
                raise ValueError(f"{id} is one of: {', '.join(options)}")
            self.pane._known.pop(id)
            self.changed(id)(str(value) if options else value)
        if click == "rerun":
            self.fresh()
        elif click and row >= 0:
            names = self.choices.get(click)
            if names is None:
                raise ValueError(f"there are no rows {click!r} to click. There is: {', '.join(self.choices) or 'none'}")
            if row >= len(names):
                raise ValueError(f"{click} has only {len(names)} rows")
            self.pick(click, names[row])
        elif click:
            if click not in known or "click" not in known[click][0].on:
                raise ValueError(f"there is no button {click!r}")
            known[click][0].on["click"]()
        ready = self.settle()
        text, *rest = self.pane.look()
        lines, before = _short_lines(text), self.told
        self.told = set(lines)
        new = [line for line in lines if line not in before]
        return ["\n".join(new or ["Nothing changed."]), *self.rest(rest, pictures, ready)]

    # Pictures.

    def picture(self, source, on_click=None):
        self.pictures += 1
        id = str(self.pictures)
        data = _as_picture(source)
        mark = hashlib.sha1(data).digest()
        if self.sent.get(id) != mark:
            self.pane.picture(id, data)
            self.sent[id] = mark
        return _widgets.image(id, on_click)

    def chart(self, height=320):
        """Matplotlib in the look of the app, also for `pyplot`."""
        os.environ["MPLBACKEND"] = "Agg"
        return self.pane.figure(height)


def _short_lines(text):
    """Without labels that come twice, and with a number instead of what has passed."""
    lines, good = [], 0
    for line, after in zip(text.split("\n"), [*text.split("\n")[1:], ""]):
        if line.startswith("✓ passed | "):
            good += 1
            if not after.startswith("✓ passed | "):
                lines.append(f"✓ passed | ({good} rows)")
                good = 0
        elif not line or not after.startswith(line + ": "):
            lines.append(line)
    return lines


def _sheet(images):
    """Many pictures as one."""
    try:
        from PIL import Image
    except ImportError:
        return [*images[:3], f"({len(images) - 3} more pictures)"]
    small = [Image.open(io.BytesIO(i)).convert("RGB") for i in images]
    across = 2 if len(small) <= 6 else 4 if len(small) <= 16 else 6
    side = 1000 // across
    for i in small:
        i.thumbnail((side - 6, side - 6))
    rows = [small[n : n + across] for n in range(0, len(small), across)]
    heights = [max(i.height for i in r) + 6 for r in rows]
    whole = Image.new("RGB", (across * side, sum(heights)))
    for n, r in enumerate(rows):
        for m, i in enumerate(r):
            whole.paste(i, (m * side, sum(heights[:n])))
    return [f"All {len(images)} pictures in one, in the same order:", _pictures.encode(whole)]


def _stamp(path):
    try:
        s = os.stat(path)
        return s.st_mtime_ns, s.st_size
    except OSError:
        return None


def _skipped(folder):
    return folder.startswith(".") or folder in PACKAGES or folder in BUILT


def _files(folder):
    """The files in it, without those of packages and builds."""
    found = []
    for where, folders, names in os.walk(folder):
        folders[:] = [f for f in folders if not _skipped(f)]
        found += [os.path.join(where, n) for n in names]
        if len(found) > MOST_FILES:
            break
    return found[:MOST_FILES]


class _Key(pickle.Pickler):
    """What a function was called with. Modules and functions change only with their files."""

    def persistent_id(self, o):
        if isinstance(o, types.ModuleType):
            return o.__name__
        if isinstance(o, types.FunctionType) and "<" not in o.__qualname__:
            return o.__module__, o.__qualname__
        return None


def _key(given):
    out = io.BytesIO()
    _Key(out).dump(given)
    return out.getvalue()


def _copy(value):
    """So that what the script does to it is not remembered."""
    try:
        return copy.deepcopy(value)
    except Exception:
        return value


def _names(rows):
    """What each row is known by when the numbers in it change: its first text that no other has."""
    for column in zip(*rows) if len({len(r) for r in rows}) == 1 else ():
        if all(isinstance(c, str) for c in column) and len(set(column)) == len(rows):
            return list(column)
    seen, names = {}, []
    for r in rows:
        r = tuple(_cell(c) for c in r)
        names.append((r, seen.get(r, 0)))
        seen[r] = seen.get(r, 0) + 1
    return names


def _as_picture(source):
    if isinstance(source, (str, os.PathLike)):
        with open(source, "rb") as file:
            source = file.read()
        try:
            _pictures.kind(source)
        except ValueError:
            from PIL import Image

            source = Image.open(io.BytesIO(source))
    elif hasattr(source, "__array_interface__") and not hasattr(source, "save"):
        import numpy as np
        from PIL import Image

        a = np.asarray(source)
        if a.dtype.kind == "f":
            a = (np.clip(a, 0, 1) * 255).round()
        source = Image.fromarray(a.astype("uint8"))
    return _pictures.encode(source)


def _cell(v):
    if v is None or v != v:
        return ""
    if isinstance(v, bool) or type(v).__name__ in ("bool_", "bool"):
        return "✓" if v else "✗"
    if hasattr(v, "dtype") and getattr(v, "ndim", 1) == 0:
        v = v.item()
    if isinstance(v, float):
        if abs(v) >= 1000:
            return f"{v:,.0f}"
        return f"{v:.2f}" if abs(v) >= 1 or v == 0 else f"{v:.4g}"
    return str(v)


def _table(data, columns=None):
    """Columns and rows of a data frame, a dict, or a list of dicts or rows."""
    if hasattr(data, "to_frame"):
        data = data.to_frame()
    if hasattr(data, "itertuples"):
        plain = type(data.index).__name__ == "RangeIndex"
        names = [str(c) for c in data.columns]
        rows = [list(r) for r in data.itertuples(index=not plain, name=None)]
        return ([] if plain else [str(data.index.name or "")]) + names, rows
    if hasattr(data, "tolist"):
        data = data.tolist()
    if isinstance(data, dict):
        if data and all(isinstance(v, (list, tuple)) for v in data.values()):
            return list(data), [list(r) for r in zip(*data.values())]
        return columns or ["", ""], [[k, v] for k, v in data.items()]
    rows = list(data)
    if rows and isinstance(rows[0], dict):
        names = columns or list(dict.fromkeys(k for r in rows for k in r))
        return names, [[r.get(n) for n in names] for r in rows]
    rows = [list(r) if isinstance(r, (list, tuple)) else [r] for r in rows]
    return columns or [""] * max(map(len, rows), default=1), rows


def _series(data, x, y):
    """x values and named lists of y values."""
    if hasattr(data, "to_frame"):
        data = data.to_frame(data.name or "value")
    if hasattr(data, "columns"):
        at = list(data[x]) if x else list(data.index)
        names = [y] if isinstance(y, str) else list(y or [c for c in data.columns if c != x])
        return at, {str(n): list(data[n]) for n in names}
    if isinstance(data, dict):
        data = dict(data)
        at = list(data.pop(x)) if isinstance(x, str) else x
        if data and not hasattr(next(iter(data.values())), "__len__"):
            return list(data), {"": list(data.values())}
        if y:
            data = {n: data[n] for n in ([y] if isinstance(y, str) else y)}
        return at, {str(k): list(v) for k, v in data.items()}
    return x, {"": list(data)}


class Event:
    """What is selected in a table, as Streamlit tells it."""

    def __init__(self, row):
        self.rows = [] if row is None else [row]
        self.selection = self


class Api:
    """The functions of `st`."""

    def __init__(self, app):
        self._app = app
        self.session_state = app.state

    def __getattr__(self, name):
        there = ", ".join(n for n in dir(Api) if not n.startswith("_"))
        raise AttributeError(f"the pane has no st.{name}. It has: {there}, session_state")

    # Text.

    def _text(self, style):
        def show(body="", *_, **__):
            self._app.add(_widgets.text(str(body), style))

        return show

    title = property(lambda self: self._text("title"))
    header = subheader = title
    caption = property(lambda self: self._text("muted"))
    text = info = property(lambda self: self._text("body"))
    code = property(lambda self: self._text("code"))
    markdown = property(lambda self: self._text("markdown"))

    def success(self, body, **_):
        self.text(f"✓ {body}")

    def error(self, body, **_):
        self.text(f"✗ {body}")

    exception = error

    def warning(self, body, **_):
        self.text(f"! {body}")

    def write(self, *things, **_):
        for thing in things:
            if hasattr(thing, "savefig"):
                self.pyplot(thing)
            elif _pictures.is_picture(thing):
                self.image(thing)
            elif hasattr(thing, "itertuples") or hasattr(thing, "to_frame") or isinstance(thing, (dict, list)):
                self.dataframe(thing)
            else:
                self.markdown(thing)

    def metric(self, label, value, delta=None, **_):
        self._app.add(
            _widgets.column(
                _widgets.text(label, "muted"),
                _widgets.text(_cell(value), "title"),
                _widgets.text(_cell(delta), "muted") if delta is not None else None,
            )
        )

    def divider(self):
        self._app.add(_widgets.divider())

    # Places.

    def container(self, **_):
        return self._app.add(Box(self._app))

    def empty(self):
        return self._app.add(Box(self._app, only_last=True))

    def columns(self, spec, **_):
        row = self._app.add(Box(self._app, "row"))
        row._items = [Box(self._app) for _ in range(spec if isinstance(spec, int) else len(spec))]
        return row._items

    def expander(self, label, **_):
        self.caption(label)
        return self.container()

    def form(self, key=None, **_):
        return self.container()

    def spinner(self, text="", **_):
        return self.container()

    def progress(self, value, text=None):
        place = self.empty()

        class Bar:
            def progress(_, value, text=None):
                with place:
                    self._app.add(_widgets.progress(value / 100 if isinstance(value, int) and value > 1 else value))

            empty = place._items.clear

        bar = Bar()
        bar.progress(value)
        return bar

    # What the user can change.

    def _input(self, label, id, widget, shown=True):
        parts = [_widgets.text(label, "muted"), widget] if label and shown else [widget]
        self._app.add(_widgets.column(*parts))

    def slider(self, label, min_value=0, max_value=100, value=None, step=None, key=None, on_change=None, **_):
        value = min_value if value is None else value
        if isinstance(value, (tuple, list)):
            raise TypeError("a slider in the pane has one value: use two sliders")
        whole = all(isinstance(n, int) for n in (min_value, max_value, value))
        id = self._app.id(label, key)
        now = min(max(self._app.value(id, value), min_value), max_value)
        now = round(now) if whole else float(now)
        step = step or (1 if whole else (max_value - min_value) / 100)
        on = self._app.changed(id, on_change)
        self._input(label, id, _widgets.slider(id, min_value, max_value, now, step, on_submit=on))
        return now

    def selectbox(self, label, options, index=0, key=None, on_change=None, format_func=str, **_):
        options = list(options)
        names = [str(format_func(o)) for o in options]
        id = self._app.id(label, key)
        now = self._app.value(id, names[index or 0] if names else "")
        if now not in names:
            now = names[0] if names else ""
        self._input(label, id, _widgets.select(id, names, now, self._app.changed(id, on_change)))
        return options[names.index(now)] if names else None

    radio = selectbox

    def select_slider(self, label, options, value=None, **more):
        options = list(options)
        return self.selectbox(label, options, options.index(value) if value in options else 0, **more)

    def checkbox(self, label, value=False, key=None, on_change=None, disabled=False, **_):
        id = self._app.id(label, key)
        now = bool(self._app.value(id, value))
        self._app.add(_widgets.checkbox(label, now, self._app.changed(id, on_change), id, disabled))
        return now

    toggle = checkbox

    def text_input(self, label, value="", key=None, placeholder="", on_change=None, **_):
        id = self._app.id(label, key)
        now = str(self._app.value(id, value))
        widget = _widgets.input(id, now, placeholder, on_submit=self._app.changed(id, on_change))
        self._input(label, id, widget)
        return now

    def number_input(self, label, min_value=None, max_value=None, value=0, step=None, **more):
        text = self.text_input(label, value, **more)
        try:
            now = type(value)(text)
        except ValueError:
            now = value
        now = now if min_value is None else max(now, min_value)
        return now if max_value is None else min(now, max_value)

    def button(self, label, key=None, on_click=None, args=(), kwargs=None, disabled=False, **_):
        id = self._app.id(label, key)
        call = functools.partial(on_click, *args, **(kwargs or {})) if on_click else None
        self._app.add(_widgets.button(label, lambda: self._app.click(id, True, call), id, disabled))
        return bool(self._app.now.pop(id, False))

    form_submit_button = button

    def folder(self, label):
        """A folder outside the project that the user picks for this program to read. None until then."""
        path = self._app.pane.folder_of(label)
        if path:
            self.caption(f"{label}: {path}")
        self.button("Change folder…" if path else f"Choose folder: {label}…", f"folder {label}",
                    self._app.pane.pick_folder, (label,))
        return path

    # Data.

    def dataframe(self, data, columns=None, key=None, on_select=None, **_):
        names, rows = _table(data, columns)
        return self._rows(names, rows, key, _names(rows[:MOST_ROWS]) if on_select else None)

    def _rows(self, names, rows, key, known):
        """`known`: what each row is known by, if one can be chosen."""
        id = self._app.id("table", key)
        row = None if known is None else self._app.chosen(id, known)
        cells = [[_cell(c) for c in r] for r in rows[:MOST_ROWS]]
        on = None if known is None else (lambda n: self._app.pick(id, known[n]))
        self._app.add(_widgets.table(id, names, cells, on))
        if len(rows) > MOST_ROWS:
            self.caption(f"The first {MOST_ROWS:,} of {len(rows):,} rows.")
        return Event(row)

    table = dataframe

    def json(self, data, **_):
        import json

        self.code(json.dumps(data, indent=2, default=str, ensure_ascii=False))

    def checks(self, rows, columns=("Case", "Why"), key=None):
        """`rows`: (passed, cell, cell, ...) each; passed is True, False, or None for not run. Failed
        ones come first, with a count above. Returns the row that is chosen, or None."""
        rows = [tuple(r) for r in rows]
        order = sorted(range(len(rows)), key=lambda n: {False: 0, None: 1, True: 2}[_state(rows[n][0])])
        states = [_state(r[0]) for r in rows]
        failed, skipped = states.count(False), states.count(None)
        good = states.count(True)
        said = f"✗ {failed} of {len(rows)} failed" if failed else f"{'✓' if good else '·'} {good} of {len(rows)} passed"
        self.text((said if rows else "· nothing to check") + (f", {skipped} not run" if skipped else ""))
        marks = {True: "✓ passed", False: "✗ failed", None: "· not run"}
        table = [[marks[states[n]], *rows[n][1:]] for n in order]
        known = _names([rows[n][1:] for n in order])
        event = self._rows(["", *columns], table, key or "checks", known)
        return rows[order[event.rows[0]]] if event.rows else None

    def tests(self, command="python -m unittest -v", watch=(), log=None):
        """Runs the tests of the project and shows each. Again when its code changes, or a file in
        `watch`. `log`: a file with what such a command printed, for tests that cannot run here."""
        self.watch(watch)
        if log is None:
            done = self.run(command)
        else:
            command = os.fspath(log)
            self.watch(log)
            try:
                with open(log, encoding="utf-8", errors="replace") as file:
                    done = subprocess.CompletedProcess(command, 0, file.read(), "")
                self.caption(f"From {os.path.basename(command)}, written {time.strftime('%Y-%m-%d %H:%M', time.localtime(os.path.getmtime(log)))}")
            except FileNotFoundError:
                return self.info(f"Not run yet: there is no {command}.")
        rows = _testlog.read(done.stdout + "\n" + done.stderr)
        count = _testlog.count(done.stdout + "\n" + done.stderr)
        if not rows or (done.returncode and not any(r[0] is False for r in rows)) or (count or 0) > len(rows):
            if rows and (count or 0) > len(rows):
                self.warning(f"Below are only {len(rows)} of {count} tests: the names of the others could not be read.")
            if log is None:
                self.text(f"{'✗' if done.returncode else '·'} `{command}` ended with code {done.returncode}")
            self.code((done.stdout + done.stderr)[-3000:])
        if rows:
            return self.checks(rows, ("Test", "Why"), key="tests")

    # Pictures.

    def image(self, image, caption=None, on_select=None, key=None, columns=None, **_):
        """One picture or a list: paths, bytes, arrays or Pillow images. With `on_select` it returns
        the number of the chosen one of a list, or the place (x, y) in a single one, or None."""
        if not isinstance(image, (list, tuple)):
            id = self._app.id("image", key)
            on = (lambda x, y: self._app.pick(id, (x, y))) if on_select else None
            self._app.add(self._app.picture(image, on))
            if caption:
                self.caption(caption)
            return self._app.picked.get(id) if on_select else None
        id, wide = self._app.id("images", key), columns or min(len(image), 4) or 1
        names = caption if isinstance(caption, (list, tuple)) else [caption] * len(image)
        known = _names([[n] for n in names]) if caption else list(range(len(image)))
        chosen = self._app.chosen(id, known) if on_select else None
        for first in range(0, len(image), wide):
            cells = []
            for n in range(first, first + wide):
                if n >= len(image):
                    cells.append(_widgets.column())
                    continue
                on = (lambda x, y, n=n: self._app.pick(id, known[n])) if on_select else None
                name = ("▸ " if n == chosen else "") + str(names[n] or "")
                cells.append(
                    _widgets.column(self._app.picture(image[n], on), _widgets.text(name, "muted") if name else None)
                )
            self._app.add(_widgets.row(*cells))
        return chosen

    def pyplot(self, fig=None, **_):
        if fig is None:
            fig = sys.modules["matplotlib.pyplot"].gcf()
        self._app.add(self._app.picture(fig))

    def figure(self, height=320):
        """An empty matplotlib figure in the look of the app."""
        return self._app.chart(height)

    def _chart(self, data, x, y, title, x_label, y_label, height, draw):
        fig = self.figure(height)
        ax = fig.subplots()
        at, lines = _series(data, x, y)
        for name, values in lines.items():
            draw(ax, range(len(values)) if at is None else at, values, name or None)
        ax.set_title(title or "")
        ax.set_xlabel(x_label or (x if isinstance(x, str) else ""))
        ax.set_ylabel(y_label or "")
        if len(lines) > 1:
            ax.legend()
        self.pyplot(fig)

    def line_chart(self, data, x=None, y=None, title="", x_label="", y_label="", height=280, **_):
        self._chart(data, x, y, title, x_label, y_label, height, lambda ax, a, b, n: ax.plot(a, b, label=n))

    def area_chart(self, data, x=None, y=None, title="", x_label="", y_label="", height=280, **_):
        def draw(ax, a, b, n):
            ax.fill_between(list(a), b, alpha=0.35, label=n)

        self._chart(data, x, y, title, x_label, y_label, height, draw)

    def scatter_chart(self, data, x=None, y=None, title="", x_label="", y_label="", height=280, **_):
        self._chart(data, x, y, title, x_label, y_label, height, lambda ax, a, b, n: ax.scatter(a, b, s=9, label=n))

    def bar_chart(self, data, x=None, y=None, title="", x_label="", y_label="", height=280, **_):
        count, seen = len(_series(data, x, y)[1]), []

        def draw(ax, a, b, n):
            places = [i + (len(seen) - (count - 1) / 2) * 0.8 / count for i in range(len(b))]
            ax.bar(places, b, 0.8 / count, label=n)
            ax.grid(axis="x", visible=False)
            few = range(0, len(b), max(1, len(b) // 12))
            ax.set_xticks(list(few), [_cell(list(a)[i]) for i in few])
            seen.append(n)

        self._chart(data, x, y, title, x_label, y_label, height, draw)

    def hist_chart(self, values, bins=30, mark=None, title="", x_label="", y_label="", height=280):
        """How often each value occurs. `mark`: {"name": value} for lines to compare with."""
        fig = self.figure(height)
        ax = fig.subplots()
        marks = mark if isinstance(mark, dict) else {} if mark is None else {_cell(mark): mark}
        muted = self._app.pane.theme()["colors"].get("muted") or "#8a8f98"
        ax.hist(list(values), bins, color=muted if marks else None, alpha=0.6 if marks else 1)
        for n, (name, value) in enumerate(marks.items()):
            ax.axvline(value, color=f"C{n}", lw=2, label=name)
        if marks:
            ax.legend()
        ax.set(title=title, xlabel=x_label, ylabel=y_label)
        self.pyplot(fig)

    def heatmap(self, rows, x=None, y=None, mark=None, middle=None, title="", x_label="", y_label="", height=300):
        """Numbers as a map: `rows` from the top, `x` and `y` the names of the columns and rows, `mark`
        (row, column) for the one it is about, `middle` the value between worse and better."""
        if hasattr(rows, "columns"):
            x, y, rows = x or list(rows.columns), y or list(rows.index), rows.values
        rows = [[float("nan") if v is None else float(v) for v in r] for r in rows]
        flat = [v for r in rows for v in r if v == v]
        fig = self.figure(height)
        ax = fig.subplots()
        more = {}
        if middle is not None:
            far = max([abs(v - middle) for v in flat] + [1e-9])
            more = {"cmap": "pane_diverging", "vmin": middle - far, "vmax": middle + far}
        drawn = ax.imshow(rows, aspect="auto", **more)
        ax.grid(False)
        for names, ticks, count in ((x, ax.set_xticks, len(rows[0])), (y, ax.set_yticks, len(rows))):
            few = range(0, count, max(1, -(-count // 16)))
            if names is not None:
                ticks(list(few), [_cell(list(names)[i]) for i in few])
        if len(flat) <= 150 and len(rows[0]) <= 16:
            for r, row in enumerate(rows):
                for c, v in enumerate(row):
                    here = mark == (r, c)
                    red, green, blue, _ = drawn.cmap(drawn.norm(v))
                    light = 0.3 * red + 0.59 * green + 0.11 * blue > 0.5
                    look = {"color": "#111318" if light else "#f4f5f7", "weight": "bold" if here else "normal"}
                    said = f"[{_cell(v)}]" if here else _cell(v)
                    ax.text(c, r, said, ha="center", va="center", fontsize=8, **look)
        else:
            fig.colorbar(drawn)
            if mark:
                ax.plot(mark[1], mark[0], "s", ms=9, mfc="none", mec="C1", mew=2)
        ax.set(title=title, xlabel=x_label, ylabel=y_label)
        self.pyplot(fig)

    # Running.

    def cache_data(self, function=None, **_):
        """Remembers what a function returned for the same arguments, until a watched file changes."""
        return self._cached(function, _copy)

    def cache_resource(self, function=None, **_):
        """The same for what cannot be copied, such as a connection."""
        return self._cached(function, lambda value: value)

    def _cached(self, function, give):
        if function is None:
            return lambda function: self._cached(function, give)
        code = function.__code__
        name = function.__qualname__, code.co_code, repr([c for c in code.co_consts if not hasattr(c, "co_code")])

        @functools.wraps(function)
        def cached(*args, **more):
            self._app.check()
            names = code.co_varnames[: code.co_argcount]
            given = {**dict(zip(names, args)), **more}
            key = name, _key(sorted((k, v) for k, v in given.items() if not k.startswith("_")))
            if key not in self._app.cache:
                cache = self._app.cache  # another one if files change meanwhile
                cache[key] = function(*args, **more)
                return give(cache[key])
            return give(self._app.cache[key])

        cached.clear = self._app.cache.clear
        return cached

    def run(self, command, input=None, timeout=300, **more):
        """Runs a command in the project folder and remembers the result until a watched file
        changes. As `subprocess.run`: returncode, stdout, stderr."""
        self._app.check()
        if not self._app.project:
            self._app.project = True
            for path in self._app.code():
                self._app.watch(path)
            if len(_files(os.getcwd())) == MOST_FILES:
                self.warning("This project has too many files to notice every change: run it again yourself.")
        key = "run", repr(command), input, repr(sorted(more.items(), key=str))
        if key not in self._app.cache:
            env = {**os.environ, "PYTHONIOENCODING": "utf-8", "PYTHONDONTWRITEBYTECODE": "1"}
            env.pop("PYTHONPATH", None)
            settings = {"env": env, "shell": isinstance(command, str), "stdin": None, **more}
            if input is not None or settings["stdin"] is None:
                settings.pop("stdin")
                settings["input"] = input or ""
            cache, began = self._app.cache, time.time_ns()
            self._app.command = began, float("inf")
            try:
                cache[key] = subprocess.run(
                    command, capture_output=True, encoding="utf-8", errors="replace", timeout=timeout, **settings
                )
            finally:
                self._app.command = began, time.time_ns()
            return cache[key]
        return self._app.cache[key]

    def load(self, path):
        """A Python file as a module of its own, for example an older version of one."""
        self.watch(path)
        name = "loaded_" + hashlib.sha1(os.path.abspath(path).encode()).hexdigest()[:12]
        spec = importlib.util.spec_from_file_location(name, path)
        module = importlib.util.module_from_spec(spec)
        sys.modules[name] = module  # dataclasses look there
        spec.loader.exec_module(module)
        return module

    def watch(self, *paths):
        """Runs again when these files change, or those in these folders. Files of the project that
        Python opens are watched anyway."""
        for path in paths:
            for one in path if isinstance(path, (list, tuple)) else [path]:
                self._app.watch(one)

    def rerun(self, **_):
        self._app.again()
        raise Stop

    def stop(self):
        raise Stop


def _state(value):
    return None if value is None else bool(value)
