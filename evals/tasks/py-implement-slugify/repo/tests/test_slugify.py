import unittest

from text_utils import slugify


class SlugifyTest(unittest.TestCase):
    def test_words(self):
        self.assertEqual(slugify("Hello World"), "hello-world")

    def test_punctuation_runs(self):
        self.assertEqual(slugify("Rust, Python & JS!"), "rust-python-js")

    def test_edges(self):
        self.assertEqual(slugify("  --Already-Slugged--  "), "already-slugged")
        self.assertEqual(slugify("Version 2.0"), "version-2-0")
        self.assertEqual(slugify(""), "")


if __name__ == "__main__":
    unittest.main()
