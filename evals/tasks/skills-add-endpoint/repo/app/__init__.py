import importlib

from app.routes import ROUTES


def dispatch(method, path, request=None):
    for m, p, name in ROUTES:
        if (m, p) == (method, path):
            return importlib.import_module("handlers." + name).handle(request)
    return 404, {"error": "not found"}
