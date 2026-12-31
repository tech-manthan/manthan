"""Queue client: recieve and acknowledge messages."""


def pull(q):
    # We recieve at most 10 at a time.
    return q[:10]
