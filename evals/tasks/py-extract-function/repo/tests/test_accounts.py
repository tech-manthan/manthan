import unittest

from accounts import change_email, invite, normalize_email, signup


class Forms(unittest.TestCase):
    def test_normalize(self):
        self.assertEqual(normalize_email("  Ann@Example.ORG "), "ann@example.org")
        with self.assertRaises(ValueError):
            normalize_email("nope")

    def test_forms(self):
        a = signup("Ann", "Ann@example.org")
        self.assertEqual(a["email"], "ann@example.org")
        self.assertEqual(change_email(a, "B@x.io")["email"], "b@x.io")
        self.assertEqual(invite(a, " C@y.com")["to"], "c@y.com")
        for f in (lambda: signup("x", "bad"), lambda: change_email({}, "a@b"), lambda: invite(a, "@x.io")):
            with self.assertRaises(ValueError):
                f()
