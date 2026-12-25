# GPU load test, 2026-12-25 (early run with the existing remote-model backend)

Setup: one rented RTX 4090 (24 GB) on RunPod Community Cloud, vLLM 0.36.0, `Qwen/Qwen3-8B`
(bf16, `--max-model-len 16384`, `--gpu-memory-utilization 0.90`, tool parser `hermes`), joined to the
private Tailscale network in userspace mode. Manthan Server on the MacBook (from `main`) served it as
an `openai_compat` model with `parallel = 64`. The test API key's plan was raised to 64 concurrent
streams and the `limits.max_concurrent_per_key` flag to 64 for the test, then both were put back.
Requests went from `oha` on the Mac → Manthan Server → Tailscale → vLLM.

Checks before the load test: `/v1/models` through Tailscale with the key (200) and without it (401);
a chat completion and a tool call (`finish_reason = tool_calls`, `get_weather {"city": "Paris"}`) through
Manthan Server.

Engine capacity reported by vLLM: KV cache 33,280 tokens (2.03 × a full 16k request).

## 50 concurrent, non-streaming, 200 requests, `max_tokens` 128

```
Summary:
  Success rate:	100.00%
  Total:	6.7484 sec
  Slowest:	2.7804 sec
  Fastest:	1.0960 sec
  Average:	1.5961 sec
  Requests/sec:	29.6367
Response time distribution:
  10.00% in 1.1657 sec
  25.00% in 1.2074 sec
  50.00% in 1.3067 sec
  75.00% in 1.5541 sec
  90.00% in 2.6395 sec
  95.00% in 2.6794 sec
  99.00% in 2.7732 sec
  99.90% in 2.7804 sec
  99.99% in 2.7804 sec
Status code distribution:
  [200] 200 responses
```

## 50 concurrent streams, 100 requests, `max_tokens` 400 (about 250-word answers)

```
Summary:
  Success rate:	100.00%
  Total:	21.5699 sec
  Slowest:	14.2463 sec
  Fastest:	0.9451 sec
  Average:	9.6919 sec
  Requests/sec:	4.6361
Response time distribution:
  10.00% in 8.3716 sec
  25.00% in 8.7487 sec
  50.00% in 9.6043 sec
  75.00% in 10.4932 sec
  90.00% in 11.3362 sec
  95.00% in 12.8202 sec
  99.00% in 14.2463 sec
  99.90% in 14.2463 sec
  99.99% in 14.2463 sec
Status code distribution:
  [200] 100 responses
```

vLLM during the streaming run: about 1,800 generated tokens per second in total, 36 requests running at
once at the peak, 0 waiting, KV cache at most 8.1 % used.

## Notes

- Exit criterion 3 asks for this with the vLLM backend from the GPU-engine workstream (registration,
  health checks, cache-aware routing). This run used the existing remote-model backend, so it is an
  early result; the run is repeated when that backend is merged.
- Qwen3 replies start with an empty `<think></think>` block. vLLM's `--reasoning-parser qwen3`, or the
  planned reply normalisation, removes it.
- The server reads every `MANTHAN_*` environment variable as a setting, so an upstream key variable must
  not start with `MANTHAN_` (the guide now says so).
