"""Small statistics helpers."""


def mean(values):
    if not values:
        raise ValueError('empty')
    return sum(values) / len(values)


def spread(values):
    return max(values) - min(values)
