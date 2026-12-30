"""The widgets, as functions. Sennit draws them; here they are only described."""

STYLES = ("title", "body", "muted", "code", "markdown")
# The field with what the user can change.
VALUE = {"checkbox": "on", "input": "value", "slider": "value", "select": "value"}
# How many rows of a table the agent gets to see.
ROWS_IN_TEXT = 50


def good_id(id):
    return 1 <= len(id.encode()) <= 200


def _short(label):
    """A label as an id."""
    return label.encode()[:190].decode(errors="ignore")


class Widget(dict):
    """What is sent for a widget, and the functions to call."""

    def __init__(self, kind, on=None, name=None, **fields):
        super().__init__(type=kind, **fields)
        self.on = {event: f for event, f in (on or {}).items() if f}
        # For an id, when the program gave none.
        self.name = name


def _children(widgets):
    return [text(w) if isinstance(w, str) else w for w in widgets if w is not None]


def column(*children):
    """Widgets below each other. A plain string is a text; None is left out."""
    return Widget("column", children=_children(children))


def row(*children):
    """Widgets beside each other."""
    return Widget("row", children=_children(children))


def scroll(*children):
    """Widgets below each other, in an area that scrolls."""
    return Widget("scroll", children=_children(children))


def text(text, style="body"):
    """`style`: title, body, muted, code or markdown."""
    if style not in STYLES:
        raise ValueError(f"style is one of {', '.join(STYLES)}, not {style!r}")
    return Widget("text", text=str(text), style=style)


def button(label, on_click=None, id=None, disabled=False):
    """Calls `on_click()`."""
    return _named("button", id, label, {"click": on_click}, {"disabled": bool(disabled)})


def checkbox(label, on=False, on_change=None, id=None, disabled=False):
    """Calls `on_change(on)`."""
    fields = {"on": bool(on), "disabled": bool(disabled)}
    return _named("checkbox", id, label, {"change": on_change}, fields)


def _named(kind, id, label, on, fields):
    w = Widget(kind, on, _short(str(label)) or kind, label=str(label))
    w.update(fields)
    if id is not None:
        w["id"] = str(id)
    return w


def input(id, value="", placeholder="", on_change=None, on_submit=None):
    """A line of text. Calls `on_change(text)` while typing and `on_submit(text)` on Enter.
    `value` is where it starts: what the user typed stays while the id does."""
    on = {"change": on_change, "submit": on_submit}
    return Widget("input", on, id=str(id), value=str(value), placeholder=str(placeholder))


def slider(id, min, max, value=None, step=1, on_change=None, on_submit=None):
    """Calls `on_change(number)` while it moves and `on_submit(number)` when it is let go."""
    value = min if value is None else value
    if not (min < max and step > 0):
        raise ValueError(f"the slider {id!r} needs min < max and step > 0")
    w = Widget(
        "slider",
        {"change": on_change, "submit": on_submit},
        id=str(id),
        min=float(min),
        max=float(max),
        step=float(step),
        value=float(value),
    )
    w.whole = all(float(n).is_integer() for n in (min, step))
    return w


def select(id, options, value=None, on_change=None):
    """One of several texts. Calls `on_change(text)`."""
    options = [str(o) for o in options]
    value = str(value) if value is not None else options[0] if options else ""
    return Widget("select", {"change": on_change}, id=str(id), options=options, value=value)


def table(id, columns, rows, on_click=None):
    """Up to 5,000 rows. Calls `on_click(row)` with the number of the row, from 0."""
    return Widget(
        "table",
        {"click": on_click},
        id=str(id),
        columns=[str(c) for c in columns],
        rows=[[str(cell) for cell in r] for r in rows],
    )


def progress(value):
    """A bar, from 0 to 1."""
    return Widget("progress", value=float(value))


def image(id, on_click=None, on_hover=None):
    """The picture sent with `picture(id, ...)`. Calls `on_click(x, y)` and `on_hover(x, y)` with
    pixels of the picture, counted from the top left. `on_hover(None, None)`: the mouse left."""
    on = {"click": on_click, "hover": on_hover}
    return Widget("image", on, id=str(id), hover=on_hover is not None)


def divider():
    """A thin line."""
    return Widget("divider")


def prepare(root):
    """The message for a tree of widgets, and its widgets with an id. Checks the ids and invents
    the missing ones."""
    taken = set()

    def collect(w):
        if not isinstance(w, Widget):
            raise TypeError(f"not a widget: {w!r}")
        if "id" in w:
            if not good_id(w["id"]):
                raise ValueError(f"an id has 1 to 200 bytes, not {w['id']!r}")
            if w["id"] in taken:
                raise ValueError(f"two widgets have the id {w['id']!r}")
            taken.add(w["id"])
        for child in w.get("children", ()):
            collect(child)

    known = {}

    def build(w):
        plain = dict(w)
        if w.name is not None and "id" not in w:
            plain["id"], n = w.name, 2
            while plain["id"] in taken:
                plain["id"], n = f"{w.name} {n}", n + 1
            taken.add(plain["id"])
        if "children" in w:
            plain["children"] = [build(child) for child in w["children"]]
        if "id" in plain:
            known[plain["id"]] = (w, plain)
        return plain

    collect(root)
    return build(root), known


def describe(w):
    """What a widget shows, as text."""
    kind = w["type"]
    if kind in ("column", "scroll"):
        return "\n".join(filter(None, map(describe, w["children"])))
    if kind == "row":
        parts = list(filter(None, map(describe, w["children"])))
        return ("\n" if any("\n" in p for p in parts) else "   ").join(parts)
    if kind == "text":
        return ("# " if w.get("style") == "title" else "") + w["text"]
    if kind == "button":
        return f"[{w['label']}]" + (" (disabled)" if w.get("disabled") else "")
    if kind == "checkbox":
        return f"[{'x' if w.get('on') else ' '}] {w['label']}"
    if kind == "input":
        return f"{w['id']}: {w.get('value', '')!r}"
    if kind == "slider":
        return f"{w['id']}: {w['value']:g} (from {w['min']:g} to {w['max']:g})"
    if kind == "select":
        return f"{w['id']}: {w.get('value', '')} (one of: {', '.join(w['options'])})"
    if kind == "table":
        rows = [w["columns"]] + w["rows"][:ROWS_IN_TEXT]
        left = len(w["rows"]) - ROWS_IN_TEXT
        return "\n".join([" | ".join(r) for r in rows] + [f"({left} more rows)"] * (left > 0))
    if kind == "progress":
        return f"{w['value']:.0%}"
    if kind == "image":
        return f"(picture {w['id']})"
    return ""
