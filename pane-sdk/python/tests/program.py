"""Starts small programs for the tests."""
import pathlib
import tempfile
import textwrap
import unittest

from sennit_pane.testing import Sennit


class ProgramTest(unittest.TestCase):
    def start(self, code, **options):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        file = pathlib.Path(folder.name) / "program.py"
        file.write_text("import sennit_pane as pane\n" + textwrap.dedent(code), encoding="utf-8")
        app = Sennit(file, **options)
        app.file = file
        self.addCleanup(app.close)
        return app
