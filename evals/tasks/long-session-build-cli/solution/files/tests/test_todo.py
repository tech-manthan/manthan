import contextlib
import io
import os
import tempfile
import unittest

import todo


class TodoTest(unittest.TestCase):
    def setUp(self):
        self.old = os.getcwd()
        self.dir = tempfile.TemporaryDirectory()
        os.chdir(self.dir.name)

    def tearDown(self):
        os.chdir(self.old)
        self.dir.cleanup()

    def run_cli(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            todo.main(list(args))
        return out.getvalue()

    def test_flow(self):
        self.run_cli("add", "a")
        self.run_cli("add", "b")
        self.run_cli("done", "1")
        self.assertEqual(self.run_cli("list", "--open"), "1. [ ] b\n")
        self.run_cli("clear")
        self.assertEqual(self.run_cli("list"), "1. [ ] b\n")
