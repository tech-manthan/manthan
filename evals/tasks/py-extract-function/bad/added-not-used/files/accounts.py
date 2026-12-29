"""Account forms."""

import re


def signup(name, email):
    if not re.fullmatch(r"[^@\s]+@[^@\s]+\.[a-z]{2,}", email.strip().lower()):
        raise ValueError("invalid email: " + email)
    return {"name": name, "email": email.strip().lower()}


def change_email(account, email):
    if not re.fullmatch(r"[^@\s]+@[^@\s]+\.[a-z]{2,}", email.strip().lower()):
        raise ValueError("invalid email: " + email)
    account["email"] = email.strip().lower()
    return account


def invite(sender, email):
    if not re.fullmatch(r"[^@\s]+@[^@\s]+\.[a-z]{2,}", email.strip().lower()):
        raise ValueError("invalid email: " + email)
    return {"from": sender["email"], "to": email.strip().lower()}


def normalize_email(email):
    clean = email.strip().lower()
    if not re.fullmatch(r"[^@\s]+@[^@\s]+\.[a-z]{2,}", clean):
        raise ValueError("invalid email: " + email)
    return clean
