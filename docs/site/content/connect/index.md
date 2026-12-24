---
title: Connect to Manthan Server
description: The base URL, API key and endpoints every client needs, and what is and is not OpenAI-compatible.
sidebar:
  order: 1
---

This page gives you the three things any client needs to talk to Manthan Server, then points to
a page per client. Manthan follows the OpenAI API, so the official OpenAI SDKs and most tools
that accept an "OpenAI base URL" work unchanged.

## What you need

| | Value |
|---|---|
| Base URL | `{public_url}/v1`, for example `https://your-server.example/v1`. On the server machine before going public: `http://<server.bind>/v1` (with the default bind, `http://127.0.0.1:8080/v1`). Ask your admin for the address |
| API key | an `mk_live_...` key from **Your account** in the web console ([Make an API key](../../getting-started/first-api-key/)) |
| Model | a model name or alias your plan may use. `GET /v1/models` lists them |

Send the key as `Authorization: Bearer mk_live_...`.

## Endpoints

| Endpoint | What it does |
|---|---|
| `POST /v1/chat/completions` | chat, with streaming, tool calls, JSON mode / JSON schema, and images for vision models |
| `POST /v1/completions` | legacy text completion (flag `features.legacy_completions`) |
| `POST /v1/embeddings` | embeddings, for models with the `embeddings` capability (flag `features.embeddings`) |
| `GET /v1/models`, `GET /v1/models/{model}` | the models you may use |
| `GET /v1/me` | your account, plan and today's usage (key scope `me:read`) |
| `GET /v1/flags` | the feature flags clients may see (key scope `flags:read`) |

## Differences from OpenAI

- `n` must be 1. `logprobs` is off unless the admin turns on the flag `features.logprobs`.
- Images must be `data:` URLs (PNG, JPEG, WebP or GIF). Remote image URLs are refused.
- `input_audio` and `file` content parts are not supported.
- Extra sampling fields `top_k`, `min_p` and `repeat_penalty` are passed to the model (the flag
  `api.extra_params_allowlist`; `typical_p` and `repeat_last_n` can be added). Other unknown
  fields are accepted and ignored.
- `system_fingerprint` is never sent. `usage.prompt_tokens_details.cached_tokens` is always 0
  unless the flag `privacy.expose_cached_tokens` is on.
- Optional header `x-manthan-priority: interactive | agent | batch`. Every response carries
  `x-request-id` (quote it when you report a problem) and model responses carry
  `x-manthan-model` with the model that answered.
- Rate-limit headers use OpenAI's names (`x-ratelimit-remaining-requests`, ...); every 429 has
  `retry-after`.
- Errors use OpenAI's error body, so SDK exceptions work as usual. See
  [Troubleshooting](../../troubleshooting/) for common codes.

There is **no Anthropic-compatible endpoint** (`/v1/messages`), and no Files, Batch, Assistants
or Responses API.

## Pages

- [Python (OpenAI SDK)](../python/)
- [JavaScript and TypeScript (OpenAI SDK)](../javascript/)
- [curl and plain HTTP](../curl/)
- [Editors and other tools](../editors/)
- [The manthan CLI](../manthan-cli/)
