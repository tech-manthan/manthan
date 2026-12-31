import unittest

from temp import c_to_f, c_to_k


class Temps(unittest.TestCase):
    def test_c_to_f(self):
        self.assertEqual(c_to_f(100), 212)

    def test_c_to_k(self):
        self.assertAlmostEqual(c_to_k(0), 273.15)
