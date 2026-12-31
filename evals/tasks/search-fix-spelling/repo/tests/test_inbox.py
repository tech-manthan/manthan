import unittest

from inbox.errors import MESSAGE
from inbox.queue import pull


class T(unittest.TestCase):
    def test(self):
        self.assertEqual(pull(list(range(20))), list(range(10)))
        self.assertEqual(MESSAGE % "q", "could not receive from q")
