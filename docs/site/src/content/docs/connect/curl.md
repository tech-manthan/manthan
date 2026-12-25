---
title: curl and plain HTTP
description: Call Manthan Server's OpenAI-compatible API with curl, including streaming.
sidebar:
  order: 4
---

By the end of this page you can call every model endpoint with `curl`, which also helps you
check a connection when an SDK or tool misbehaves. On Windows, type `curl.exe` (plain `curl` is
an alias for `Invoke-WebRequest` in Windows PowerShell 5.1); the JSON bodies are piped in so
PowerShell's quoting does not change them.

```bash title="macOS and Linux"
export BASE="https://your-server.example"   # your public_url
export KEY="mk_live_..."
```

```powershell title="Windows (PowerShell)"
$BASE = "https://your-server.example"   # your public_url
$KEY = "mk_live_..."
```

## Models

```bash title="macOS and Linux"
curl -s "$BASE/v1/models" -H "Authorization: Bearer $KEY"
```

```powershell title="Windows (PowerShell)"
curl.exe -s "$BASE/v1/models" -H "Authorization: Bearer $KEY"
```

## Chat

```bash title="macOS and Linux"
curl -s "$BASE/v1/chat/completions" \
  -H "Authorization: Bearer $KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "my-model", "messages": [{"role": "user", "content": "Hello"}], "max_tokens": 100}'
```

```powershell title="Windows (PowerShell)"
'{"model": "my-model", "messages": [{"role": "user", "content": "Hello"}], "max_tokens": 100}' |
  curl.exe -s "$BASE/v1/chat/completions" `
    -H "Authorization: Bearer $KEY" `
    -H "Content-Type: application/json" `
    --data-binary "@-"
```

In **Command Prompt** (`cmd.exe`) single quotes are not quotes, so a body in `'...'` is split at
every space and the server answers `invalid_json`. Put the body in double quotes and write each
quote inside it as `\"`, or save the body in a file and send it with `-d @body.json`:

```bat title="Windows (Command Prompt)"
set BASE=https://your-server.example
set KEY=mk_live_...
curl -s "%BASE%/v1/chat/completions" -H "Authorization: Bearer %KEY%" -H "Content-Type: application/json" -d "{\"model\": \"my-model\", \"messages\": [{\"role\": \"user\", \"content\": \"Hello\"}]}"
```

Every `POST` needs `Content-Type: application/json`; without it the answer is
`415 unsupported_media_type`.

## Stream

`-N` turns off curl's buffering so you see tokens as they arrive:

```bash title="macOS and Linux"
curl -N "$BASE/v1/chat/completions" \
  -H "Authorization: Bearer $KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "my-model", "stream": true, "messages": [{"role": "user", "content": "Count to five"}]}'
```

```powershell title="Windows (PowerShell)"
'{"model": "my-model", "stream": true, "messages": [{"role": "user", "content": "Count to five"}]}' |
  curl.exe -N "$BASE/v1/chat/completions" `
    -H "Authorization: Bearer $KEY" `
    -H "Content-Type: application/json" `
    --data-binary "@-"
```

The stream is `data: {...}` lines ending with `data: [DONE]`. Lines that start with `:` are
comments: `: keep-alive` while nothing else is sent, and `: queue position=...` while your
request waits for a free slot. SSE clients ignore them.

## Embeddings

```bash title="macOS and Linux"
curl -s "$BASE/v1/embeddings" \
  -H "Authorization: Bearer $KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "my-embedding-model", "input": "some text"}'
```

```powershell title="Windows (PowerShell)"
'{"model": "my-embedding-model", "input": "some text"}' |
  curl.exe -s "$BASE/v1/embeddings" `
    -H "Authorization: Bearer $KEY" `
    -H "Content-Type: application/json" `
    --data-binary "@-"
```

## Your account and limits

```bash title="macOS and Linux"
curl -s "$BASE/v1/me" -H "Authorization: Bearer $KEY"
```

```powershell title="Windows (PowerShell)"
curl.exe -s "$BASE/v1/me" -H "Authorization: Bearer $KEY"
```

shows your plan's limits (`rpm`, `tokens_per_day`, `concurrent_streams`, `max_context`,
`max_output_tokens`) and today's usage. Add `-i` to any model request to see the
`x-ratelimit-*` headers.

## Health

`GET /healthz` (is the process up) and `GET /readyz` (is it ready to serve models) need no key.
