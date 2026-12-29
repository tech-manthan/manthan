from app.utils.dates import parse_iso


def days_between(a, b):
    return (parse_iso(b) - parse_iso(a)).days
