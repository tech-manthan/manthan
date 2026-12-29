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

    def delete(self, note_id: int) -> None:
        """Removes a note; KeyError if there is none."""
        del self.notes[note_id]

    def tag(self, note_id: int, tag: str) -> None:
        """Adds a tag to a note."""
        self.notes[note_id]["tags"].add(tag)

    def by_tag(self, tag: str) -> list[int]:
        """Returns the ids of notes with this tag, in id order."""
        return sorted(i for i, n in self.notes.items() if tag in n["tags"])

    def export_markdown(self) -> str:
        """Returns all notes as Markdown, one list item per note."""
        lines = []
        for i in sorted(self.notes):
            n = self.notes[i]
            tags = "".join(f" #{t}" for t in sorted(n["tags"]))
            lines.append(f"- [{i}] {n['text']}{tags}")
        return "\n".join(lines) + ("\n" if lines else "")

    def search(self, text: str) -> list[int]:
        """Returns the ids of notes containing the text, ignoring case."""
        return sorted(i for i, n in self.notes.items() if text.lower() in n["text"].lower())
