import unittest

from shop.models import Order, User
from shop.models.order import Order as O2
from shop.models.user import User as U2
from shop.service import receipt


class Split(unittest.TestCase):
    def test_same_classes(self):
        self.assertIs(Order, O2)
        self.assertIs(User, U2)

    def test_receipt(self):
        self.assertEqual(receipt(7, User(1, "Ann"), 12.5), "order 7 for Ann (#1): 12.50")
