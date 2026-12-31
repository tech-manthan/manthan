"""Parsing money amounts from the bank export."""


def parse_amount(text):
    """`"12.50"` -> 12.5; `"-3"` -> -3.0."""
    return float(text.strip().replace(",", "."))
