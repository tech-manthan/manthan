import unittest

from notebook import Notebook


class NotebookTest(unittest.TestCase):
    def test_add_and_get(self):
        nb = Notebook()
        a = nb.add("one")
        b = nb.add("two")
        self.assertEqual((a, b), (1, 2))
        self.assertEqual(nb.get(b), "two")

    def test_more(self):
        nb = Notebook()
        a = nb.add("x")
        nb.tag(a, "t")
        self.assertEqual(nb.by_tag("t"), [a])
        self.assertEqual(nb.search("X"), [a])
        self.assertEqual(nb.export_markdown(), "- [1] x #t\n")
        nb.delete(a)
        with self.assertRaises(KeyError):
            nb.delete(a)
