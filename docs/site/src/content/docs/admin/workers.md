---
title: Workers page
description: See the GPU workers that registered with your server, how busy each one is, and remove one you no longer use.
sidebar:
  order: 20
---

**Models → Workers** in the console lists the inference workers that registered with this
server: machines with a graphics card that run vLLM, SGLang or llama-server and announce
themselves with a worker token. Only admins see the page. To add a worker, follow
[GPU worker](../gpu-worker/) (your own PC) or [GPU in the cloud](../gpu-runpod/).

## What each card shows

| Part | Meaning |
|---|---|
| Name and engine | The worker's `WORKER_NAME`, its engine (vLLM, SGLang, llama-server) and the engine version it reported |
| State | **Ready**: gets requests. **Not heard from**: no heartbeat within `ops.workers.heartbeat_timeout`, so it gets none. **Finishing its requests**: draining, takes nothing new. **Down**: it reported its engine down, or stayed silent |
| Last heartbeat | How long ago the worker last reported; hover for the exact time |
| Address | The base URL the server sends requests to (`WORKER_URL`) |
| Serves | The model names the worker announced, and LoRA adapters it has loaded |
| Running, waiting | Requests running and waiting inside the engine at the last heartbeat |
| KV cache in use | How full the engine's KV cache was at the last heartbeat (a dash when the engine does not report it) |

The page asks the server again every five seconds, so states and numbers follow the workers
without a reload. The title line counts how many workers take requests right now.

The same list comes from the API: `GET /admin/workers` with an admin's access token.

## Remove a worker

**Remove** asks first, then forgets the worker (`DELETE /admin/workers/{worker_id}`). The server
sends it no more requests. A worker script that keeps running registers again with its token,
so to keep a machine away, stop the script on it, or take its token out of
`cluster.workers.tokens` and restart the server.

## If a worker shows as down

- The worker script stopped, or the machine left the Tailscale network: start the script again
  (`~/manthan-worker.sh`), and check `tailscale status` on both machines.
- The engine stopped: the script reports **Down** when the engine's `/health` fails. Start vLLM
  or SGLang again.
- Models served only by workers do not make the server's `/readyz` fail, so a load balancer keeps
  the server in service while a worker is away. Requests for such a model get `503` until a
  worker serving it is back.
