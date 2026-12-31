"""Date helpers."""

from datetime import date, timedelta


def next_weekday(d):
    """The next Monday-to-Friday day after d."""
    d += timedelta(days=1)
    while d.weekday() >= 5:
        d += timedelta(days=1)
    return d


def iso(d):
    return d.isoformat()


def parse_iso(text):
    return date.fromisoformat(text)
