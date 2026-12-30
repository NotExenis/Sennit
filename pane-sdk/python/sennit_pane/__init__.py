"""Write programs that fill a pane of the Sennit editor.

    import sennit_pane as pane

    def greet():
        pane.show(pane.text("Hello!", "title"))

    pane.show(pane.button("Say hello", on_click=greet))
    pane.run()

`print` goes to the program's log. See README.md.
"""
from . import _stdio

__version__ = "0.1.0"
_stdio.take()

from ._pane import Pane as _Pane  # noqa: E402
from ._pictures import png  # noqa: E402
from ._widgets import (  # noqa: E402
    button,
    checkbox,
    column,
    divider,
    image,
    input,
    progress,
    row,
    scroll,
    select,
    slider,
    table,
    text,
)

_pane = _Pane()
copy = _pane.copy
data_dir = _pane.data_dir
figure = _pane.figure
folder = _pane.folder
folder_of = _pane.folder_of
later = _pane.later
lock = _pane.lock
look = _pane.look
offer = _pane.offer
on = _pane.on
open_file = _pane.open_file
pick_folder = _pane.pick_folder
picture = _pane.picture
run = _pane.run
send = _pane.send
set = _pane.set
show = _pane.show
theme = _pane.theme
title = _pane.title
tool = _pane.tool
value = _pane.value

_app = None


def __getattr__(name):
    """`from sennit_pane import st` turns the program into a script that Sennit runs again and again.
    The first time it does not return: from there on the script is run by `_script`."""
    global _app
    if name != "st":
        raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
    if _app is None:
        import os
        import sys

        from ._script import App

        try:
            _app = App(_pane, os.path.abspath(sys.modules["__main__"].__file__))
            _app.start()
        except AttributeError as e:  # would look as if there were no `st`
            raise RuntimeError(e) from e
        os._exit(0)
    return _app.api
