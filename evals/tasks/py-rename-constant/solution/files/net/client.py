from net import settings


def attempts():
    return list(range(1, settings.RETRY_LIMIT + 1))
