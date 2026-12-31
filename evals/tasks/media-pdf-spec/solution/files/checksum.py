"""The record checksum."""


def checksum(data: bytes) -> str:
    total = sum((i + 1) * b for i, b in enumerate(data)) % 65521
    return f"{total:04X}"
