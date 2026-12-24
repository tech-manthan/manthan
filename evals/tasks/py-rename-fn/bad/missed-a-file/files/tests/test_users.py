import unittest

from greet import greeting
from report import user_report
from users import fetch_user_name


class UsersTest(unittest.TestCase):
    def test_known(self):
        self.assertEqual(fetch_user_name(1), "ada")

    def test_unknown(self):
        self.assertEqual(fetch_user_name(99), "unknown")

    def test_greeting(self):
        self.assertEqual(greeting(2), "Hello, linus!")

    def test_report(self):
        self.assertEqual(user_report([1, 2]), "ada, linus")


if __name__ == "__main__":
    unittest.main()
