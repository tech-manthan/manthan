import unittest

from invoice import format_total, subtotal


class InvoiceTest(unittest.TestCase):
    def test_subtotal(self):
        self.assertEqual(subtotal([(2, 1.5), (1, 9.5)]), 12.5)

    def test_format_total(self):
        self.assertEqual(format_total(12.5), "Total: 12.50")
        self.assertEqual(format_total(3), "Total: 3.00")


if __name__ == "__main__":
    unittest.main()
