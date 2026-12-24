"""Greetings."""

from users import fetch_user_name


def greeting(user_id):
    return f"Hello, {fetch_user_name(user_id)}!"
