import unittest

from settings import effective, get_setting


class SettingsTest(unittest.TestCase):
    def test_present(self):
        self.assertEqual(get_setting({"port": 1}, "port", 2), 1)

    def test_missing_gives_default(self):
        self.assertEqual(get_setting({}, "port", 2), 2)
        self.assertIsNone(get_setting({}, "port"))

    def test_falsy_values_are_kept(self):
        self.assertEqual(get_setting({"debug": False}, "debug", True), False)

    def test_effective(self):
        self.assertEqual(effective({"debug": True}), {"port": 8000, "debug": True})


if __name__ == "__main__":
    unittest.main()
