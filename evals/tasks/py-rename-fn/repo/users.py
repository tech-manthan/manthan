"""User records."""

USERS = {1: "ada", 2: "linus"}


def get_user_name(user_id):
    """The user's name, or "unknown"."""
    return USERS.get(user_id, "unknown")
