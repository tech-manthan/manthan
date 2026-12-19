# Streaming (SSE) contract

Applies to `POST /v1/chat/completions` and `POST /v1/completions` with `"stream": true`. The goal is that the **official OpenAI SDKs (Python, Node) and generic SSE clients work unchanged**: everything Manthan adds is an SSE *comment*, and SSE parsers ignore comments.

## Response headers

```
HTTP/1.1 200 OK
content-type: text/event-stream; charset=utf-8
cache-control: no-cache, no-transform
x-accel-buffering: no
x-request-id: req_…
x-manthan-model: <resolved model name>
x-ratelimit-…: (see api.md)
```

- No `content-encoding` (compression is disabled for SSE). No `content-length`. HTTP/1.1 uses chunked transfer; HTTP/2 uses ordinary DATA frames.
- `connection: keep-alive` is sent on HTTP/1.1 only (it is forbidden in HTTP/2).
- Each event is flushed as soon as it is written. No buffering layer may sit between the stream and the socket.

## Framing

Every event is one line `data: <json>` followed by a blank line, so the bytes are `data: {...}\n\n`. JSON is compact (no newlines inside). If a payload ever contains a line break, each line gets its own `data:` prefix, so it stays one event. Comments containing CR or LF are refused (`SseFrame::to_wire` returns an error). Lines from a backend end at CR, LF or CR LF, as in browsers. **Backend bytes are never relayed**: the gateway parses each event into a typed chunk and writes a new frame, and drops backend comments (R1-3). Manthan never sends `event:`, `id:` or `retry:` fields, which matches OpenAI.

```
data: {"id":"chatcmpl-…","object":"chat.completion.chunk","created":1797638400,"model":"main-chat","choices":[{"index":0,"delta":{"role":"assistant","content":""},"logprobs":null,"finish_reason":null}]}

data: {"id":"chatcmpl-…","object":"chat.completion.chunk","created":1797638400,"model":"main-chat","choices":[{"index":0,"delta":{"content":"Hello"},"logprobs":null,"finish_reason":null}]}

data: {"id":"chatcmpl-…","object":"chat.completion.chunk","created":1797638400,"model":"main-chat","choices":[{"index":0,"delta":{},"logprobs":null,"finish_reason":"stop"}]}

data: [DONE]

```

Rules (identical to OpenAI):
1. The first chunk's delta carries `"role":"assistant"`.
2. All chunks of one response share `id`, `created` and `model` `system_fingerprint` is always stripped, as in non-streaming responses ([api.md](api.md#post-v1chatcompletions)).
3. Every chunk has `choices[].finish_reason`: `null` until the last content chunk, which has `stop`, `length`, `tool_calls` or `content_filter`. The field is always present, as `null`, never missing.
4. **Tool calls** stream as `delta.tool_calls[]` items with `index`. The first fragment of each call carries `id`, `type: "function"` and `function.name`; later fragments carry only `index` and `function.arguments` pieces, which the client concatenates. The finish reason is then `tool_calls`. Fragments are forwarded unchanged; the gateway never buffers, parses or repairs `arguments`, so the concatenation may be invalid JSON and the client must handle that ([api.md](api.md#post-v1chatcompletions)).
5. With `stream_options: {"include_usage": true}`, every chunk carries `"usage": null`, and one extra chunk with `"choices": []` and the full `usage` object is sent **after** the finish chunk and **before** `[DONE]`. Without it, chunks carry no `usage` field.
6. The stream ends with `data: [DONE]\n\n`. Then the server closes the response body.
7. `reasoning_content` deltas (thinking models) are passed through in `delta.reasoning_content` when the flag `features.reasoning_content` is on.
8. Completions (`/v1/completions`) stream `text_completion` objects with `choices[].text` pieces, and follow the same rules 2, 3, 5 and 6.

## Comments: keep-alive and queue position

SSE comment lines start with `:`. OpenAI SDKs and `EventSource` ignore them. Manthan uses them for exactly two purposes:

| Comment | When |
|---|---|
| `: queue position=<n> wait_ms=<ms>\n\n` | When the request enters the queue, then whenever its position changes, at most once per second. `n` is 1-based (1 = next). `wait_ms` is the time spent waiting so far. Sent only while the request is queued, and only if the flag `streaming.queue_position_comments` is on |
| `: keep-alive\n\n` | Whenever nothing at all has been written for `streaming.keepalive_interval` (default 15 s): while queued, while the model is loading, and during long prefill. Keeps tunnels and proxies (Tailscale Funnel, Cloudflare) from closing idle connections (§9.4) |

The format is fixed (key=value pairs separated by spaces) so Manthan's own CLI can parse it. Other clients must not depend on it.

## When the headers are sent (admission vs queueing)

1. Authentication, validation, flag checks, plan/model access, rate limit (`rpm`), daily tokens, concurrency limits, and the **queue-full** check all happen **before** any byte is sent. Failures are ordinary JSON errors with the proper HTTP status (400/401/403/404/429), so SDK retries and `Retry-After` work.
2. Once the request is admitted to the queue, the server sends `200` and the SSE headers **immediately**, then queue comments and keep-alives until the backend produces the first token.
3. Non-streaming requests (`stream` false or absent) wait silently and get one JSON response or one JSON error. A queue timeout there is a normal 504 `queue_timeout`.

## Errors after the stream started

If an error happens after the headers were sent, the server writes one event with the standard error object, then closes the stream **without** `[DONE]`:

```
data: {"error":{"message":"The request waited too long in the queue.","type":"server_error","code":"queue_timeout","param":null}}

```

The OpenAI Python and Node SDKs raise an `APIError` when a chunk carries an `error` key. Allowed codes: `queue_timeout`, `backend_error`, `backend_timeout`, `model_unavailable`, `shutting_down`, `internal_error` ([errors.md](errors.md#mid-stream-codes)). Usage is recorded with `status = 'error'` and the tokens produced so far.

## Client disconnect

- Disconnect is detected when a write fails or the connection's body stream is dropped (axum/hyper drops the response future). Detection must not depend on a keep-alive write: the gateway also watches the connection, so a queued request whose client has left is noticed within 1 s.
- **Queued request:** it is removed from the queue at once, and nothing is sent to the backend.
- **Running request:** the upstream request to the sidecar is dropped, which aborts generation in `llama-server` and frees the slot. Target: the slot is free **within 1 s** (Phase 1 exit criterion 7).
- **Model loading:** the load continues (other requests may need the model), but the request is removed from the queue.
- Usage is recorded with `status = 'cancelled'`, counting prompt tokens if prefill started and the completion tokens streamed so far. These count toward `tokens_per_day`.
- Metrics: `manthan_stream_disconnects_total{model,phase="queued|running"}`, and slot-free latency in `manthan_cancel_seconds`.
- **Stalled reader:** a client that keeps the connection open but stops reading is treated as disconnected after `limits.stream_write_stall_timeout` (GAP-04), so TCP back-pressure cannot hold a slot for the full `limits.request_timeout`.
- Non-streaming requests are cancelled the same way when the client goes away.

## Shutdown

On SIGTERM, new requests get 503 `shutting_down`. Streams already running may finish for up to `server.shutdown_grace`. After that, each remaining stream receives the `shutting_down` error event and is closed. Queued requests get the error event at once.

## Timeouts

| Timeout | Source | Result |
|---|---|---|
| Queue wait | flag `ops.queue.max_wait` | `queue_timeout` |
| No bytes from backend | flag `limits.upstream_idle_timeout` | `backend_timeout` |
| Total request time after dequeue | flag `limits.request_timeout` | `backend_timeout` |
| Client accepts no bytes (stalled reader) | flag `limits.stream_write_stall_timeout` | stream aborted, backend request cancelled, usage `cancelled` (no error event: the client is not reading) |
