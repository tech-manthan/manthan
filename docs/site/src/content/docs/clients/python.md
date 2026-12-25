---
title: Python
description: Install and use the Manthan client library for Python.
sidebar:
  order: 2
---

By the end of this page you will call your Manthan models, and your server's own API, from
Python with the `manthan` package. It needs Python 3.10 or newer and nothing else: it uses only
the standard library.

## Install from source

The package is not on PyPI yet. Install it from a copy of the Manthan source into your project's
virtual environment:

```bash title="macOS and Linux"
python3 -m venv .venv && source .venv/bin/activate
pip install path/to/manthan/sdk/clients/python
# or, with uv:  uv pip install path/to/manthan/sdk/clients/python
```

```powershell title="Windows (PowerShell)"
py -m venv .venv; .venv\Scripts\Activate.ps1
pip install path\to\manthan\sdk\clients\python
```

Then give it your server's address and an API key, either as arguments or in the environment:

```bash
export MANTHANSDK_BASE_URL="https://your-server.example"   # your public_url
export MANTHANSDK_API_KEY="mk_live_..."
```

Create the key under **API keys** in the web UI ([first API key](../../getting-started/first-api-key/)).

## Chat

```python
from manthan import Manthan

client = Manthan()  # or Manthan(base_url="https://your-server.example", api_key="mk_live_...")

reply = client.chat.completions.create(
    model="main-chat",
    messages=[{"role": "user", "content": "Write a haiku about rivers."}],
    max_tokens=100,
)
print(reply.choices[0].message.content)
print(reply.usage.total_tokens)
```

Answers are plain dicts, so `reply["choices"][0]["message"]["content"]` works too, and
`json.dumps(reply)` gives the server's JSON. `manthan.types` has a `TypedDict` for every body.
Use a model name from `client.models.list()`.

## Streaming

```python
stream = client.chat.completions.create(
    model="main-chat",
    messages=[{"role": "user", "content": "Count to five."}],
    stream=True,
    stream_options={"include_usage": True},
)
with stream:
    for chunk in stream:
        if chunk.choices:
            print(chunk.choices[0].delta.get("content") or "", end="", flush=True)
```

Leaving the `with` block (or calling `stream.close()`) closes the connection, and the server stops
generating.

## Completions, embeddings, models

```python
client.completions.create(model="main-chat", prompt="Once upon a time", max_tokens=30)
vectors = client.embeddings.create(model="embed", input=["first text", "second text"])
for m in client.models.list().data:
    print(m.id)
```

## Your account, usage and keys

```python
me = client.me.retrieve()
print(me.plan.tokens_per_day, me.usage_today.total_tokens)
print(client.flags.list().flags)

# Managing keys needs a signed-in session, not a key:
session = Manthan(base_url="https://your-server.example")
session.auth.login(email="you@example.com", password="...")
key = session.api_keys.create(name="laptop")
print(key.key)            # shown only once
session.api_keys.revoke(key.id)
```

## Admin

Sign in as an admin, then use `client.admin`:

```python
admin = Manthan(base_url="https://your-server.example")
admin.auth.login(email="admin@example.com", password="...")

for user in admin.paginate("/admin/users", {"limit": 100}):
    print(user.email, user.role)
admin.admin.users.update("usr_...", plan="team")
admin.admin.invites.create(role="member", max_uses=1)
print(admin.admin.usage.summary(group_by="model").data)
admin.admin.flags.set_override("features.embeddings", False, note="maintenance")
admin.admin.models.load("mdl_...")
```

Also there: `admin.waitlist`, `admin.aliases`, `admin.plans`, `admin.flags` (rules, explain,
history), `admin.catalog` (search, downloads, Ollama import), `admin.audit()`, `admin.stats()`.

## Errors

```python
from manthan import NotFoundError, RateLimitError, FeatureDisabledError, APIError

try:
    client.chat.completions.create(model="nope", messages=[{"role": "user", "content": "hi"}])
except NotFoundError as e:
    print(e.code, e.param, e.request_id)   # model_not_found model req_...
except RateLimitError as e:
    print("retry after", e.retry_after)
except FeatureDisabledError as e:
    print("switched off by", e.flag)
except APIError as e:
    print(e.status, e.code, e.message)
```

`APIConnectionError` (and its `APITimeoutError`) mean the server was not reached in time.

## Options

| Argument | Default | What it does |
|---|---|---|
| `base_url` | `MANTHANSDK_BASE_URL` | The server's address |
| `api_key` | `MANTHANSDK_API_KEY` | An API key or an access token |
| `timeout` | `600` | Seconds for connecting and for each read |
| `max_retries` | `2` | Retries on 429, 5xx (not 501) and connection errors |
| `default_headers` | none | Sent on every request, e.g. `{"x-manthan-priority": "batch"}` |
| `transport` | urllib | A callable for tests; `manthan.MockTransport` records requests |

Every method also takes `extra_headers`, `timeout` and `max_retries`. Any other route:
`client.call("operation_id", {"path_param": "..."})` or `client.request("GET", "/path")`.
