"""Geometry helpers."""

import math


def circle_area(r):
    """Returns the area of a circle of radius r."""
    return math.pi * r * r


def circle_perimeter(r: float) -> float:
    """Returns the perimeter of a circle of radius r."""
    return 2 * math.pi * r


def square_area(side: float) -> float:
    """Returns the area of a square."""
    return side * side


def square_diagonal(side: float) -> float:
    """Returns the diagonal of a square."""
    return side * math.sqrt(2)
