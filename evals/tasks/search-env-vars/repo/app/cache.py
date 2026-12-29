from os import environ

TTL = int(environ.get("CACHE_TTL", 60))
