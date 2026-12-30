"""Notices that the code of the running program was changed, so that Sennit can start it again."""
import functools
import os
import site
import sys
import sysconfig

INSTALLED = tuple(
    os.path.normcase(os.path.abspath(p)) + os.sep
    for p in {
        *(sysconfig.get_path(k) for k in ("stdlib", "platstdlib", "purelib", "platlib")),
        site.getusersitepackages(),
        os.path.dirname(__file__),
    }
    if p
)


class Code:
    """The Python files the program has loaded, without installed packages."""

    def __init__(self):
        self._first = {}  # path: how it was when it was first seen
        self._last = None
        self.changed()

    def changed(self):
        """Whether files are different now, for the second time in a row, and all of them can be
        read as Python: somebody may be in the middle of a change."""
        now = {}
        for module in list(sys.modules.values()):
            path = getattr(module, "__file__", None)
            if isinstance(path, str) and path.endswith((".py", ".pyw")):
                path = os.path.abspath(path)
                if not os.path.normcase(path).startswith(INSTALLED):
                    now[path] = _content(path)
                    self._first.setdefault(path, now[path])
        different = {p: s for p, s in now.items() if s != self._first[p]}
        settled, self._last = different == self._last, different
        return bool(different) and settled and all(map(_is_python, different))


def _content(path):
    try:
        s = os.stat(path)
        return _read(path, s.st_mtime_ns, s.st_size)
    except OSError:
        return None


@functools.lru_cache(2000)
def _read(path, time, size):
    """Saving a file again changes only its time."""
    with open(path, "rb") as file:
        return hash(file.read())


def _is_python(path):
    try:
        with open(path, "rb") as file:
            compile(file.read(), path, "exec", dont_inherit=True)
        return True
    except (OSError, SyntaxError, ValueError):
        return False
