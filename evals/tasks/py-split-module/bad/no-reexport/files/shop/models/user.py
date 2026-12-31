"""Users."""


class User:
    def __init__(self, uid, name):
        self.uid = uid
        self.name = name

    def display(self):
        return f"{self.name} (#{self.uid})"
