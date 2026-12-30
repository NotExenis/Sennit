"""A lock between programs, for files in the data folder."""
import os
import time


class Lock:
    """Held by one program at a time, also when two Sennit windows run the same one. The system
    lets go of it when the program ends, however that happens.

        with pane.lock():
            ...
    """

    def __init__(self, path, timeout=10):
        self.path = path
        self.timeout = timeout
        self._file = None

    def __enter__(self):
        file = os.open(self.path, os.O_RDWR | os.O_CREAT, 0o600)
        until = time.monotonic() + self.timeout
        while not _try(file):
            if time.monotonic() >= until:
                os.close(file)
                raise TimeoutError(f"another program holds {self.path}")
            time.sleep(0.05)
        self._file = file
        return self

    def __exit__(self, *_):
        _let_go(self._file)
        os.close(self._file)
        self._file = None


if os.name == "nt":
    import msvcrt

    def _try(file):
        try:
            os.lseek(file, 0, os.SEEK_SET)
            msvcrt.locking(file, msvcrt.LK_NBLCK, 1)
            return True
        except OSError:
            return False

    def _let_go(file):
        os.lseek(file, 0, os.SEEK_SET)
        msvcrt.locking(file, msvcrt.LK_UNLCK, 1)

else:
    import fcntl

    def _try(file):
        try:
            fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return True
        except BlockingIOError:
            return False

    def _let_go(file):
        fcntl.flock(file, fcntl.LOCK_UN)
