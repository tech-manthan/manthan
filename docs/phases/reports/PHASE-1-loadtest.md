# Phase 1 load test (1.J)

Measured 2026-12-23 on branch `ws/p1-j-e2e` (based on `main` 5fa985e), release build of
`manthan-server`. Raw results: `loadtest/results/{concurrency,mixed,disconnect,overflow}.json`.
Driver: `loadtest/loadtest.py` (Python standard library, one thread per stream, raw SSE over
`http.client`) plus `oha` for the overflow burst.

## Machine and setup

| Item | Value |
|---|---|
| Machine | MacBook Air, Apple M4 (8-core GPU), 16 GB unified memory, fanless, on mains power |
| macOS | 26.7.4 |
| llama.cpp | Homebrew `llama-server` `version: 0.5.0 (build 11146, commit 7fe450e19)` |
| oha | 1.17.0 |
| Main model | `main` = Qwen3-4B-Instruct-2507 Q4_K_M (`unsloth__Qwen3-4B-Instruct-2507-GGUF__Qwen3-4B-Instruct-2507-Q4_K_M.gguf`), `ctx_size = 8192`, `parallel = 4`, `load_mode = always` |
| Second model | `second` = Qwen3.5-0.8B Q4_K_M, `ctx_size = 4096`, `parallel = 2`, `load_mode = on_demand`, `idle_unload = 30s`, `--reasoning-budget 0` |
| Server | scratch instance on `127.0.0.1:18180` (metrics `127.0.0.1:18181`), own `manthan.toml` and SQLite data dir in a temp dir, `mailer = log` |
| Caller | one admin user on a `loadtest` plan (rpm 100000, 100M tokens/day, 64 concurrent streams), flag `limits.max_concurrent_per_key = 0`, one API key |
| Request | streaming chat, `max_tokens = 128` (unless stated), `temperature = 0.7`, `stream_options.include_usage`, a ~30-token story prompt |

**Caveat:** the user's live server (`127.0.0.1:8080`, its own `llama-server` with Qwen3-4B,
`parallel = 2`) kept running during every run, so both shared the GPU. It received no load from
these tests, but any traffic it served at the same time would lower these numbers.

**Definitions.** TTFT = client-side time from sending the request to the first content chunk,
so it includes queue wait. Tokens/s per stream = `(completion_tokens − 1) / (last chunk − first
chunk)`. Total tokens/s = all completion tokens of the level / wall time of the level. RSS = peak
resident set size sampled every 0.5 s with `ps` (the model file is memory-mapped, so llama-server's
RSS includes the mapped weights).

## Results

### 1 → 8 → 16 concurrent streams on the main model

| Concurrent streams | Requests | 200 | 429 | TTFT p50 | TTFT p95 | Tokens/s per stream (p50 / min) | Total tokens/s | Peak RSS server | Peak RSS llama-server |
|---|---|---|---|---|---|---|---|---|---|
| 1 | 2 (sequential) | 2 | 0 | 0.20 s | 0.33 s | 24.0 / 23.2 | 23.2 | 38.7 MB | 3586 MB |
| 8 | 8 | 8 | 0 | 10.4 s | 20.0 s | 6.3 / 5.8 | 24.5 | 22.3 MB | 3668 MB |
| 16 | 16 | 16 | 0 | 37.3 s | 74.5 s | 5.2 / 4.9 | 20.4 | 18.9 MB | 3626 MB |

- Total throughput stays at about 20–25 tokens/s whatever the concurrency, as Phase 0 measured
  (test-models.md § 1, finding 1): concurrent users share one fixed token budget.
- With 4 slots, streams 5–16 wait in the queue (default `ops.queue.max_depth = 16`, so none is
  refused). That wait is the TTFT growth: at 16 streams the last wave starts after three earlier
  waves of 128 tokens.
- The gateway itself uses under 40 MB.

### Two models, the second loaded on demand

4 streams to `main` and 4 to `second` at the same time, with `second` unloaded at the start.

| Model | Requests | 200 | TTFT p50 | TTFT p95 | Tokens/s per stream (p50) | Peak RSS |
|---|---|---|---|---|---|---|
| `main` (loaded) | 4 | 4 | 0.64 s | 1.18 s | 4.3 | llama-server 3599 MB |
| `second` (cold, on demand) | 4 | 4 | 14.5 s | 23.1 s | 10.5 | llama-server 744 MB |

- Combined throughput 15.6 tokens/s over 32.8 s; gateway peak RSS 39.6 MB; both sidecars
  together 4.3 GB, within the default `models.memory_budget_mb = 9216`.
- Idle unload works: `second` went `ready` → `unloaded` 30.1 s after its last request
  (`idle_unload = 30s`) and its llama-server process exited (RSS list after idle shows only the
  main sidecar).
- A cold load **with the GPU idle** answered in 2.75 s TTFT (then 42.7 tokens/s). Under load from
  the main model the cold start took 14.5 s (p50) in this run and 29.8 s in an earlier identical
  run: loading competes with generation on the GPU. Clients see keep-alive comments meanwhile.

### Client disconnects mid-stream

4 streams with `max_tokens = 512`; each client closes its socket after 10 content chunks.

| Check | Result |
|---|---|
| Slots busy back to 0 after the last disconnect | **0.215 s** (polled `/admin/models` runtime) |
| `manthan_cancel_seconds` | 4 observations, 2 ≤ 0.25 s, 4 ≤ 0.5 s |
| Billed tokens (`/admin/usage/events`) | 10, 10, 10, 10 completion tokens, status `cancelled`: equal to what each client received, so **nothing is billed after the disconnect** |
| `manthan_requests_total{status="cancelled"}` | 4 |
| Next request | 200, TTFT 0.09 s |

Exit criterion 7 ("client disconnect frees the slot within 1 s") holds.

### Queue overflow → 429

Flag `ops.queue.max_depth = 2` set live, 4 slots, so 6 requests fit.

| Load | 200 | 429 | `Retry-After` |
|---|---|---|---|
| 16 concurrent streams (`max_tokens = 64`) | 6 | 10 | `1` on every 429 |
| `oha` burst: 24 concurrent non-streaming requests (`max_tokens = 16`) | 6 | 18 | (oha does not record headers) |

Metrics after both: `manthan_rate_limited_total{model="main",code="queue_full"} 28`,
`manthan_http_requests_total{route="/v1/chat/completions",status="429"} 28`. The admitted streams
ran at 5.9 tokens/s each (p50).

## Exact commands

Run from the worktree root, one scenario at a time (each starts and stops its own scratch server
and llama-server sidecars; the models are read from the main checkout's `models/`, read-only):

```sh
cargo build -j 4 --release -p manthan-server
python3 loadtest/loadtest.py concurrency --models-dir ~/manthan-apps/models \
  --workdir /tmp/manthan/lt-conc --out loadtest/results/concurrency.json
python3 loadtest/loadtest.py mixed --models-dir ~/manthan-apps/models \
  --workdir /tmp/manthan/lt-mixed --out loadtest/results/mixed.json
python3 loadtest/loadtest.py disconnect --models-dir ~/manthan-apps/models \
  --workdir /tmp/manthan/lt-disc --out loadtest/results/disconnect.json
python3 loadtest/loadtest.py overflow --models-dir ~/manthan-apps/models \
  --workdir /tmp/manthan/lt-over --out loadtest/results/overflow.json
```

The same through `just` (defaults: port 18180, metrics 18181, a temp work dir, results in
`loadtest/results/<scenario>.json`): `just loadtest concurrency --models-dir <dir>`, and likewise
`mixed`, `disconnect`, `overflow`. The `oha` command the overflow scenario runs (key elided):

```sh
oha --no-tui --output-format json -n 24 -c 24 -m POST -H 'content-type: application/json' \
  -H 'authorization: Bearer $KEY' \
  -d '{"model": "main", "max_tokens": 16, "messages": [{"role": "user", "content": "Say hello."}]}' \
  http://127.0.0.1:18180/v1/chat/completions
```

## Related: OpenAI SDK compatibility run

`just sdk-test --models-dir ~/manthan-apps/models --port 18180` (scratch server
with Qwen3.5-0.8B `parallel = 2` and Qwen3-Embedding-0.6B on demand): Python `openai` 3.76.1
9/9 tests passed, Node `openai` 7.82.1 7/7 passed (models, chat streaming and not, usage chunk,
tool calls streaming and not, a tool-result turn, legacy completions, embeddings float and
base64, error mapping, client abort).
