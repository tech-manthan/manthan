from net.settings import RETRY_LIMIT, TIMEOUT


def budget():
    """Seconds a job may take, retries included."""
    return RETRY_LIMIT * TIMEOUT
