"""Account forms."""

import re

EMAIL = re.compile(r"[^@\s]+@[^@\s]+\.[a-z]{2,}")


def normalize_email(email):
    """The email trimmed and lower-cased; ValueError when it is not an address."""
    clean = email.strip().lower()
    if not EMAIL.fullmatch(clean):
        raise ValueError("invalid email: " + email)
    return clean


def signup(name, email):
    return {"name": name, "email": normalize_email(email)}


def change_email(account, email):
    account["email"] = normalize_email(email)
    return account


def invite(sender, email):
    return {"from": sender["email"], "to": normalize_email(email)}
