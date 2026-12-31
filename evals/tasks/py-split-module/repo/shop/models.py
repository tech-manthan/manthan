"""Data models."""


class User:
    def __init__(self, uid, name):
        self.uid = uid
        self.name = name

    def display(self):
        return f"{self.name} (#{self.uid})"


class Order:
    def __init__(self, oid, user, total):
        self.oid = oid
        self.user = user
        self.total = total

    def summary(self):
        return f"order {self.oid} for {self.user.display()}: {self.total:.2f}"
