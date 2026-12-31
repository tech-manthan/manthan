"""Password rules."""


def valid_password(password):
    return (
        len(password) >= 12
        and any(c.islower() for c in password)
        and any(c.isupper() for c in password)
        and any(c.isdigit() for c in password)
        and not any(c.isspace() for c in password)
    )
