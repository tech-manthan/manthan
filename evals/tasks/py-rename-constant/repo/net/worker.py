from net.settings import MAX_RETRIES, TIMEOUT


def budget():
    """Seconds a job may take, retries included."""
    return MAX_RETRIES * TIMEOUT
