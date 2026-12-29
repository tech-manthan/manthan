import unittest

from temp import c_to_f, c_to_k, f_to_c


class Temps(unittest.TestCase):
    def test_c_to_f(self):
        self.assertEqual(c_to_f(100), 212)

    def test_f_to_c(self):
        self.assertAlmostEqual(f_to_c(212), 100)
        self.assertAlmostEqual(f_to_c(32), 0)

    def test_c_to_k(self):
        self.assertAlmostEqual(c_to_k(0), 273.15)
