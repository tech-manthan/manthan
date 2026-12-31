"""Money: exchange between currencies with the day's rates."""

RATES = {"EUR": 1.0, "USD": 1.08, "GBP": 0.86}


def convert(amount, src, dst):
    """Converts `amount` from currency `src` to `dst`."""
    return amount / RATES[src] * RATES[dst]
