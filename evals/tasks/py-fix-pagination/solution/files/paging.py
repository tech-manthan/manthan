"""Pagination."""


def page(items, number, size):
    """Items of page `number` (1-based) with `size` items per page."""
    start = (number - 1) * size
    return items[start:start + size]


def page_count(total, size):
    return -(-total // size)
