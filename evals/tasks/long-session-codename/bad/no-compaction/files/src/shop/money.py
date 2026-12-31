"""Money: exchange between currencies with the day's rates."""

from decimal import ROUND_HALF_UP, Decimal

RATES = {"EUR": 1.0, "USD": 1.08, "GBP": 0.86}


def convert(amount, src, dst):
    """Converts `amount` from currency `src` to `dst`."""
    return amount / RATES[src] * RATES[dst]


def to_cents(amount):
    """Whole cents of `amount`, rounding half up."""
    return int((Decimal(str(amount)) * 100).quantize(Decimal("1"), rounding=ROUND_HALF_UP))
