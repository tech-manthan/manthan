---
title: Responses API
description: Use POST /v1/responses with the OpenAI SDKs, with tools, streaming and stored responses that continue a conversation.
sidebar:
  order: 11
---

By the end of this page you will call `POST /v1/responses`, the newer OpenAI API that the
OpenAI Agents SDK and many tools use, against your Manthan models. Manthan runs it on the same
models, queue, quotas and usage as chat completions.

Your admin turns on the flag `features.responses_api` for you. `SERVER_URL` and `API_KEY` below
are your own shell variables: your server's public address and an API key with the
`inference` scope. `my-model` stands for a name from `GET /v1/models`.

## A first response

```python
import os
from openai import OpenAI

client = OpenAI(base_url=os.environ["SERVER_URL"] + "/v1", api_key=os.environ["API_KEY"])

response = client.responses.create(
    model="my-model",
    instructions="Answer in one sentence.",
    input="Why is the sky blue?",
)
print(response.output_text)
```

With curl:

```sh
curl -s "$SERVER_URL/v1/responses" -H "Authorization: Bearer $API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model": "my-model", "input": "Why is the sky blue?"}'
```

## Continue a conversation

Responses are stored by default (`"store": true`), so the next request can point at the last
one instead of sending the whole conversation again:

```python
follow_up = client.responses.create(
    model="my-model",
    previous_response_id=response.id,
    input="And at sunset?",
)
```

- Only you can read, continue or delete your responses; for anyone else they do not exist (404).
- They are kept for `api.responses.store_ttl` (30 days unless your admin changed it).
- `instructions` are not carried over: send them again with each request if you need them.
- `"store": false` keeps nothing; such a response cannot be continued or fetched.
- `GET /v1/responses/{id}` returns a stored response, `DELETE /v1/responses/{id}` deletes it.

## Tools

Function tools work as in OpenAI's API. The model answers with a `function_call` item; you run
the function and send its result back as a `function_call_output` item:

```python
tools = [{
    "type": "function",
    "name": "get_weather",
    "description": "The weather in a city",
    "parameters": {"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"]},
}]
first = client.responses.create(model="my-model", input="Weather in Pune?", tools=tools)
call = next(item for item in first.output if item.type == "function_call")
second = client.responses.create(
    model="my-model",
    previous_response_id=first.id,
    input=[{"type": "function_call_output", "call_id": call.call_id, "output": "31 °C, sunny"}],
    tools=tools,
)
print(second.output_text)
```

Only `function` tools are supported; built-in tools such as `web_search` or `file_search`
answer `400 unsupported_parameter`.

## Streaming

```python
stream = client.responses.create(model="my-model", input="Count to five.", stream=True)
for event in stream:
    if event.type == "response.output_text.delta":
        print(event.delta, end="", flush=True)
```

The events are `response.created`, `response.in_progress`, `response.output_item.added`,
`response.content_part.added`, `response.output_text.delta` (or
`response.function_call_arguments.delta`), the matching `…done` events, and finally
`response.completed` (`response.incomplete` when `max_output_tokens` cut it). Each has a
`sequence_number`. A streamed response is stored when the stream ends.

## Structured output

`text.format` with `{"type": "json_schema", "name": …, "schema": …}` constrains the answer to a
JSON schema on models that support it (most llama.cpp, vLLM and SGLang models).

## What differs from OpenAI

- `reasoning`, built-in tools, `include`, `truncation` and background mode are not supported.
- Errors use the OpenAI error body with Manthan's codes ([Errors](../../reference/api/)).
- Usage is recorded under the endpoint `responses`.
