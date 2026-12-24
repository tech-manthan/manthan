"""Text helpers."""

import re


def slugify(text):
    """A URL slug: lower case ASCII letters and digits, every other run of characters replaced
    by a single hyphen, no hyphen at the start or end."""
    return re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")
