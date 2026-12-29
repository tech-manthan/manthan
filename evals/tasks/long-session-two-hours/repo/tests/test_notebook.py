import unittest

from notebook import Notebook


class NotebookTest(unittest.TestCase):
    def test_add_and_get(self):
        nb = Notebook()
        a = nb.add("one")
        b = nb.add("two")
        self.assertEqual((a, b), (1, 2))
        self.assertEqual(nb.get(b), "two")
