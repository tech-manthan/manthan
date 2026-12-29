---
name: new-endpoint
description: Steps to add an HTTP endpoint to this service. Use when adding or changing an endpoint.
---

# Adding an endpoint

1. Write the handler in `handlers/<name>.py` as a function `handle(request)` that returns a
   `(status, body_dict)` tuple.
2. Register it in `app/routes.py`: add `("<METHOD>", "<path>", "<name>")` to `ROUTES`.
3. Add a test `tests/test_<name>.py` that calls `app.dispatch("<METHOD>", "<path>")` and
   checks status and body.
