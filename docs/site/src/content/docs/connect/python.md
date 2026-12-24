---
title: Python (OpenAI SDK)
description: Use Manthan Server from Python with the official openai package.
sidebar:
  order: 2
---

By the end of this page you will call your Manthan models from Python with the official
`openai` package. Only the base URL and the key change.

## Set up

```bash title="macOS and Linux"
pip install openai
export MANTHAN_BASE_URL="https://your-server.example/v1"   # {public_url}/v1
export MANTHAN_API_KEY="mk_live_..."
```

```powershell title="Windows (PowerShell)"
pip install openai
$env:MANTHAN_BASE_URL = "https://your-server.example/v1"   # {public_url}/v1
$env:MANTHAN_API_KEY = "mk_live_..."
```

## Chat

```python
import os
from openai import OpenAI

client = OpenAI(
    base_url=os.environ["MANTHAN_BASE_URL"],
    api_key=os.environ["MANTHAN_API_KEY"],
)

reply = client.chat.completions.create(
    model="my-model",  # example: a name from client.models.list()
    messages=[{"role": "user", "content": "Write a haiku about rivers."}],
    max_tokens=200,
)
print(reply.choices[0].message.content)
```

## Stream

```python
stream = client.chat.completions.create(
    model="my-model",
    messages=[{"role": "user", "content": "Count to five."}],
    stream=True,
    stream_options={"include_usage": True},
)
for chunk in stream:
    if chunk.choices and chunk.choices[0].delta.content:
        print(chunk.choices[0].delta.content, end="", flush=True)
```

## List models

```python
for m in client.models.list():
    print(m.id)
```

## Tool calls and JSON

Tool calls (`tools=[...]`) and `response_format={"type": "json_schema", ...}` work as with
OpenAI on models with the `tools` and `json_schema` capabilities. The server does not repair
tool-call arguments: parse `function.arguments` yourself and handle invalid JSON.

## Embeddings

```python
emb = client.embeddings.create(model="my-embedding-model", input=["first text", "second text"])
print(len(emb.data[0].embedding))
```

## Errors

The SDK raises its usual exceptions. `e.code` holds Manthan's error code, for example
`model_not_found`, `rate_limit_exceeded` or `tokens_per_day_exceeded`. On a 429, wait for the
`retry-after` header; the SDK's built-in retries do this.
