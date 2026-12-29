import unittest

from shop.customers import busy, customer_name
from shop.orders import open_orders, order_label


class Shop(unittest.TestCase):
    def test_all(self):
        c = {"name": "ann lee"}
        orders = [{"id": i, "customer": c, "closed": i == 0} for i in range(4)]
        self.assertEqual(order_label(orders[1]), "#1 for Ann Lee")
        self.assertEqual(len(open_orders(orders)), 3)
        self.assertTrue(busy(c, orders))
        self.assertEqual(customer_name(c), "Ann Lee")
