from net import settings


def attempts():
    return list(range(1, settings.MAX_RETRIES + 1))
