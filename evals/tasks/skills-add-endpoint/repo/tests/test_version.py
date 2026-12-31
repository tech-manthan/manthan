import unittest

import app


class Version(unittest.TestCase):
    def test_version(self):
        self.assertEqual(app.dispatch("GET", "/version"), (200, {"version": "1.0"}))
