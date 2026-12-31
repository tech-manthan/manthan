"""Inventory."""


class Inventory:
    def __init__(self):
        self.items = {}

    def add(self, sku, qty):
        self.items[sku] = qty

    def remove(self, sku, qty):
        self.items[sku] -= qty

    def total(self):
        return sum(self.items.values())
