"""Shopping carts."""


class Cart:
    def __init__(self):
        self.lines = []

    def add(self, sku, qty, unit_price):
        self.lines.append((sku, qty, unit_price))

    def total(self):
        return sum(qty * price for _, qty, price in self.lines)
