import os


def host():
    return os.environ.get(
        "SMTP_HOST",
        "localhost",
    )
