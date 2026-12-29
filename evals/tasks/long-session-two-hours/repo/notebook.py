"""A small notebook of text notes."""


class Notebook:
    def __init__(self):
        self.notes = {}
        self.next_id = 1

    def add(self, text: str) -> int:
        """Returns the id of the new note."""
        note_id = self.next_id
        self.notes[note_id] = {"text": text, "tags": set()}
        self.next_id += 1
        return note_id

    def get(self, note_id: int) -> str:
        """Returns the text of a note."""
        return self.notes[note_id]["text"]
