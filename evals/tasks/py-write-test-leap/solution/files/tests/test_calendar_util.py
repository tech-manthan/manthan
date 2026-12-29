import unittest

from calendar_util import is_leap


class Leap(unittest.TestCase):
    def test_cases(self):
        self.assertFalse(is_leap(2023))
        self.assertFalse(is_leap(2026))
        self.assertTrue(is_leap(2024))
        self.assertFalse(is_leap(1900))
        self.assertTrue(is_leap(2000))
