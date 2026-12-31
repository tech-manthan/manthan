"""Points on a map."""

from dataclasses import dataclass


@dataclass
class Point:
    name: str
    lat: float
    lon: float
    tags: tuple = ()

    def moved(self, dlat, dlon):
        return Point(self.name, self.lat + dlat, self.lon + dlon, list(self.tags))
