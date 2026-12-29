import unittest

from stats import mean, spread


class Stats(unittest.TestCase):
    def test_mean(self):
        self.assertEqual(mean([1, 2, 3]), 2)

    def test_mean_of_empty(self):
        self.assertRaises(ValueError, mean, [])

    def test_spread(self):
        self.assertEqual(spread([4, 1, 9]), 8)
