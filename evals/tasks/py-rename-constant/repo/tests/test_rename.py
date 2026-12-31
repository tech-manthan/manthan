import unittest

from net import settings
from net.client import attempts
from net.worker import budget


class Renamed(unittest.TestCase):
    def test_constant(self):
        self.assertEqual(settings.RETRY_LIMIT, 3)
        self.assertFalse(hasattr(settings, "MAX_RETRIES"))

    def test_users(self):
        self.assertEqual(attempts(), [1, 2, 3])
        self.assertEqual(budget(), 30)
