import dataclasses
import unittest

from geo import Point


class PointTest(unittest.TestCase):
    def test_is_a_dataclass(self):
        self.assertTrue(dataclasses.is_dataclass(Point))
        self.assertEqual([f.name for f in dataclasses.fields(Point)], ["name", "lat", "lon", "tags"])

    def test_behaviour(self):
        a = Point("a", 1.0, 2.0)
        b = Point("a", 1.0, 2.0)
        self.assertEqual(a, b)
        a.tags.append("x")
        self.assertEqual(b.tags, [], "each point has its own tag list")
        self.assertEqual(repr(Point("p", 1, 2, ["t"])), "Point(name='p', lat=1, lon=2, tags=['t'])")
        self.assertEqual(a.moved(1, 1), Point("a", 2.0, 3.0, ["x"]))
