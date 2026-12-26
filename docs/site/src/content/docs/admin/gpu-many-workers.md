---
title: Several GPUs
description: Serve one model from several GPU workers, and how Manthan spreads requests over them with prefix affinity, KV-cache admission and fallbacks.
sidebar:
  order: 22
---

One model can be served by any number of GPU workers: your desktop, a laptop and a rented pod
at the same time. Each one is set up as in [GPU worker (NVIDIA)](../gpu-worker/) and announces
the same model name. The server sends each request to one of them.

## Add another worker

1. Make one more worker token (`openssl rand -hex 32`) and add it to the server's list,
   separated by a comma, then restart the server:

   ```sh
   export MANTHAN_CLUSTER__WORKERS__TOKENS='<token of gpu-pc>,<token of gpu-laptop>'
   ```

   Each worker needs its own token: a token already used by another worker is refused with
   `409 already_exists`.
2. Make sure `cluster.workers.allowed_base_urls` covers the new address.
3. Start vLLM on the new machine with the **same** `--served-model-name` and engine key, and run
   the worker script with its own `WORKER_NAME` and `WORKER_TOKEN`.
4. `GET /admin/workers` now lists both. Each one is `routable` while its heartbeats arrive.

Workers do not need the same card. A 6 GB laptop and a 12 GB desktop can serve the same model
name, as long as the model fits on both; the one with more room simply takes more requests.
Set `--max-num-seqs` on each engine to what it can run at once and report it as
`max_concurrency` in the heartbeat (or let the model's `parallel` stand for every worker).

## How a worker is chosen

For every request the server takes the workers that are ready, heard from within
`ops.workers.heartbeat_timeout`, and serve the model (and the LoRA adapter, if one was asked
for). Then:

| Flag | Off (default) | On |
|---|---|---|
| `routing.prefix_affinity` | the least loaded worker | requests that start the same way (same system prompt, tools and first message, as an agent's turns do) go to the same worker, where that start is still in the KV cache and need not be computed again; unless that worker is much busier than the others |
| `routing.kv_admission` | a worker's KV cache is not looked at | a worker whose KV cache is full (95 % or more, or too few free blocks for the prompt) gets nothing new; when every worker is full the request waits in the queue or is answered `503 model_unavailable` with `Retry-After: 1` |
| `routing.fallbacks.enabled` | a failed request fails | a worker that answers with a 5xx, times out or is unreachable is skipped and the next one is tried, but only before anything was streamed; then the model's `fallbacks` (see [Routing](../routing/)) |

"Load" is the requests this server runs on the worker plus those the worker reported as
running and waiting, compared with its `max_concurrency`. The server's queue holds requests
while every worker is busy: the model's capacity is the sum of its workers'.

## Watch it

`/metrics` has:

| Metric | What it shows |
|---|---|
| `manthan_worker_up{worker}` | 1 while the worker gets requests |
| `manthan_worker_kv_usage{worker}` | its KV cache use, 0 to 1 |
| `manthan_route_decisions_total{model,reason}` | why a worker was picked: `only`, `affinity`, `least_load`, or why none: `no_worker`, `no_kv_room` |
| `manthan_fallbacks_total{model,kind}` | requests sent on to the next `worker` or fallback `model` |

The server log has a `routed` line per request (at `debug`) with the worker and the reason.

## A worker goes away

Switch a PC off and its heartbeats stop. After `ops.workers.heartbeat_timeout` (30 s by
default) it gets no more requests and `GET /admin/workers` shows it `down`; requests running on
it fail. When it comes back its script registers again. `DELETE /admin/workers/{worker_id}`
removes a worker for good (until it registers again).
