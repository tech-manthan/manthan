"""Greetings."""

from users import get_user_name


def greeting(user_id):
    return f"Hello, {get_user_name(user_id)}!"
