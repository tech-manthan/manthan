---
title: Anthropic Messages API
description: Point the Anthropic SDK or any Messages API client at Manthan Server with POST /v1/messages.
sidebar:
  order: 12
---

By the end of this page you will use the Anthropic SDK (or a tool built on it) with your
Manthan models. Manthan answers `POST /v1/messages` in the Anthropic shape: system prompt,
messages, tools with `tool_use` and `tool_result`, streaming events and Anthropic-style errors.
Requests run on the same models, queue, quotas and usage as chat completions.

Your admin turns on the flag `features.anthropic_messages` for you. `SERVER_URL` and `API_KEY`
are your own shell variables: the server's public address and an API key with the `inference`
scope. `my-model` stands for a name from `GET /v1/models`.

## Python

```python
import os
import anthropic

client = anthropic.Anthropic(base_url=os.environ["SERVER_URL"], api_key=os.environ["API_KEY"])

message = client.messages.create(
    model="my-model",
    max_tokens=512,
    system="Answer briefly.",
    messages=[{"role": "user", "content": "Why is the sky blue?"}],
)
print(message.content[0].text)
```

The base URL is the server's address **without** `/v1`: the SDK adds `/v1/messages` itself. It
sends the key as `x-api-key` and an `anthropic-version` header; Manthan accepts both (and
`Authorization: Bearer` too).

## TypeScript

```ts
import Anthropic from "@anthropic-ai/sdk";

const client = new Anthropic({ baseURL: process.env.SERVER_URL, apiKey: process.env.API_KEY });
const message = await client.messages.create({
  model: "my-model",
  max_tokens: 512,
  messages: [{ role: "user", content: "Why is the sky blue?" }],
});
```

## curl

```sh
curl -s "$SERVER_URL/v1/messages" \
  -H "x-api-key: $API_KEY" -H 'anthropic-version: 2023-06-01' -H 'content-type: application/json' \
  -d '{"model": "my-model", "max_tokens": 256, "messages": [{"role": "user", "content": "Hello"}]}'
```

## Tools

```python
tools = [{
    "name": "get_weather",
    "description": "The weather in a city",
    "input_schema": {"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"]},
}]
first = client.messages.create(model="my-model", max_tokens=512, tools=tools,
    messages=[{"role": "user", "content": "Weather in Pune?"}])
use = next(block for block in first.content if block.type == "tool_use")
second = client.messages.create(model="my-model", max_tokens=512, tools=tools, messages=[
    {"role": "user", "content": "Weather in Pune?"},
    {"role": "assistant", "content": first.content},
    {"role": "user", "content": [{"type": "tool_result", "tool_use_id": use.id, "content": "31 °C, sunny"}]},
])
```

`tool_choice` takes `auto`, `any`, `none` or `{"type": "tool", "name": …}`. Only custom tools
(with `input_schema`) are supported; Anthropic's server tools answer `400`.

## Streaming

```python
with client.messages.stream(model="my-model", max_tokens=512,
        messages=[{"role": "user", "content": "Count to five."}]) as stream:
    for text in stream.text_stream:
        print(text, end="", flush=True)
```

The events are `message_start`, `content_block_start`, `content_block_delta` (`text_delta` or
`input_json_delta`), `content_block_stop`, `message_delta` (with `stop_reason` and usage) and
`message_stop`. An error during a stream arrives as an `error` event.

## Errors

Errors have the Anthropic body, so the SDK raises its usual exceptions:

```json
{"type": "error", "error": {"type": "rate_limit_error", "message": "…"}}
```

The Manthan error code (for example `tokens_per_day_exceeded`) is in the
`x-manthan-error-code` header, and `Retry-After` is set where it applies.

## What differs from Anthropic

- Images work as base64 or URL sources on models with the `vision` capability.
- `thinking`, prompt caching, documents, citations and server tools are not supported;
  `top_k` is ignored.
- `stop_reason` is `end_turn`, `max_tokens` or `tool_use`.
- Usage is recorded under the endpoint `messages`.
