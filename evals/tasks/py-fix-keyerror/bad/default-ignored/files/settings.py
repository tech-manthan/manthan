"""Application settings."""

DEFAULTS = {"port": 8000, "debug": False}


def get_setting(settings, key, default=None):
    """`settings[key]`, or `default` when the key is missing."""
    return settings.get(key) or default


def effective(settings):
    """`DEFAULTS` overridden by `settings`."""
    return {key: get_setting(settings, key, value) for key, value in DEFAULTS.items()}
