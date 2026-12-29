"""Points on a map."""

from dataclasses import dataclass, field


@dataclass
class Point:
    name: str
    lat: float
    lon: float
    tags: list = field(default_factory=list)

    def moved(self, dlat, dlon):
        return Point(self.name, self.lat + dlat, self.lon + dlon, list(self.tags))
