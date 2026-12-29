import unittest

import app


class Health(unittest.TestCase):
    def test_health(self):
        self.assertEqual(app.dispatch("GET", "/health"), (200, {"status": "ok"}))
