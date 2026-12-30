"""Keeps stdin and stdout for the messages, so that nothing else in the program can use them.

`print`, C libraries and started programs that write to stdout end up on stderr, which Sennit
shows as the program's log. A stray line on stdout would otherwise stop the program.
"""
import os
import sys
import tempfile

_pipes = None


def take():
    """Moves both pipes out of reach. Does nothing in a terminal, where no Sennit listens."""
    global _pipes
    if _pipes or sys.stdin is None or sys.stdin.isatty():
        return
    try:
        read, write = os.dup(0), os.dup(1)
    except OSError:
        return
    if os.name == "nt":
        import msvcrt

        msvcrt.setmode(read, os.O_BINARY)
        msvcrt.setmode(write, os.O_BINARY)
    try:
        nothing = os.open(os.devnull, os.O_RDONLY)
    except OSError:
        # Locked in, some versions of Windows refuse it. An empty file does for Python.
        nothing, os.devnull = tempfile.mkstemp(prefix="nothing-")
    os.dup2(nothing, 0)
    os.close(nothing)
    os.dup2(2, 1)
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(
                encoding="utf-8", errors="backslashreplace", line_buffering=True
            )
    _pipes = (read, write)


def give_back():
    """Undoes `take`, for programs that only test pane programs."""
    global _pipes
    if _pipes:
        sys.stdout.flush()
        for number, pipe in enumerate(_pipes):
            os.dup2(pipe, number)
            os.close(pipe)
        _pipes = None


def pipes():
    return _pipes


def lines(read):
    """The lines that arrive, until the pipe is closed. Not buffered by Python, whose lock would
    get in the way when the program ends while this waits."""
    rest = b""
    while True:
        try:
            chunk = os.read(read, 65536)
        except OSError:
            return
        if not chunk:
            return
        *whole, rest = (rest + chunk).split(b"\n")
        yield from whole


def write_all(write, data):
    view = memoryview(data)
    while view:
        view = view[os.write(write, view) :]
