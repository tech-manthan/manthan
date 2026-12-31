"""Queue client: receive and acknowledge messages."""


def pull(q):
    # We receive at most 10 at a time.
    return q[:10]
