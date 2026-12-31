"""Prints the settings the app runs with."""

import tomllib

from vendor.defaults import DEFAULTS


def settings():
    merged = dict(DEFAULTS)
    with open("config/app.toml", "rb") as f:
        merged.update(tomllib.load(f).get("app", {}))
    return merged


if __name__ == "__main__":
    print(settings()["timeout_secs"])
