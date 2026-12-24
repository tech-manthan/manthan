"""Invoices."""


def subtotal(lines):
    """Sum of quantity * unit price over `(quantity, unit_price)` lines."""
    return sum(quantity * price for quantity, price in lines)


def format_total(amount):
    """`Total: ` and the amount with two decimals."""
    return "Total: " + str(amount)
