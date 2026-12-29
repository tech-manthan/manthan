import unittest
from datetime import date

from app.billing import due_date
from app.reports import days_between
from app.shipping import ship_on
from app.timeutil import iso, next_weekday, parse_iso


class Moved(unittest.TestCase):
    def test_helpers(self):
        self.assertEqual(next_weekday(date(2026, 12, 4)), date(2026, 12, 7))
        self.assertEqual(parse_iso(iso(date(2026, 1, 2))), date(2026, 1, 2))

    def test_users(self):
        self.assertEqual(due_date(date(2026, 12, 5)), "2026-12-07")
        self.assertEqual(ship_on(date(2026, 12, 1)), date(2026, 12, 2))
        self.assertEqual(days_between("2026-01-01", "2026-01-31"), 30)

    def test_old_module_gone(self):
        with self.assertRaises(ImportError):
            __import__("app.utils.dates")
