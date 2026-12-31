"""Inventory."""


class Inventory:
    def __init__(self):
        self.items = {}

    def add(self, sku, qty):
        self.items[sku] = self.items.get(sku, 0) + qty

    def remove(self, sku, qty):
        if self.items[sku] < qty:
            raise ValueError("not enough stock")
        self.items[sku] -= qty
        if self.items[sku] == 0:
            del self.items[sku]

    def total(self):
        return sum(self.items.values())
