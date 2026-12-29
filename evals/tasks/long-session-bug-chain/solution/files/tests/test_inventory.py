import unittest

from inventory import Inventory


class InventoryTest(unittest.TestCase):
    def test_add_twice_adds_up(self):
        inv = Inventory()
        inv.add("a", 2)
        inv.add("a", 3)
        self.assertEqual(inv.items["a"], 5)

    def test_remove_too_many(self):
        inv = Inventory()
        inv.add("a", 1)
        with self.assertRaises(ValueError):
            inv.remove("a", 2)
        self.assertEqual(inv.items["a"], 1)

    def test_remove_unknown(self):
        with self.assertRaises(KeyError):
            Inventory().remove("zz", 1)

    def test_sold_out_sku_is_removed(self):
        inv = Inventory()
        inv.add("a", 1)
        inv.remove("a", 1)
        self.assertNotIn("a", inv.items)
