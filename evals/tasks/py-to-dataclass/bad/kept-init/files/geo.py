"""Points on a map."""


from dataclasses import dataclass


@dataclass(eq=False, repr=False, init=False)
class Point:
    name: str
    lat: float
    lon: float
    tags: list

    def __init__(self, name, lat, lon, tags=None):
        self.name = name
        self.lat = lat
        self.lon = lon
        self.tags = tags if tags is not None else []

    def __eq__(self, other):
        if not isinstance(other, Point):
            return NotImplemented
        return (self.name, self.lat, self.lon, self.tags) == (other.name, other.lat, other.lon, other.tags)

    def __repr__(self):
        return f"Point(name={self.name!r}, lat={self.lat!r}, lon={self.lon!r}, tags={self.tags!r})"

    def moved(self, dlat, dlon):
        return Point(self.name, self.lat + dlat, self.lon + dlon, list(self.tags))
