---
title: GPU in the cloud (RunPod)
description: Rent an NVIDIA GPU on RunPod for a few hours, connect it over Tailscale, register it as a Manthan worker and switch it off afterwards.
sidebar:
  order: 21
---

No NVIDIA card? Rent one for a few hours. This page uses [RunPod](https://www.runpod.io); the
same steps work on any provider that gives you a Linux machine with an NVIDIA card and a
terminal (Vast.ai, Lambda). Read [GPU worker (NVIDIA)](../gpu-worker/) first: this page only
lists what is different.

## What it costs

| Provider | Good for | Typical price (late 2026) |
|---|---|---|
| [RunPod](https://www.runpod.io) | Easy start; "Community" (cheaper) or "Secure" cloud | RTX 4090 about $0.34 (Community) to $0.89 (Secure) an hour; L4 about $0.69 |
| [Vast.ai](https://vast.ai) | Cheapest; a marketplace of individual hosts | RTX 4090 about $0.40–0.60 an hour |
| [Lambda](https://lambda.ai) | Managed, reliable, bigger cards | A100 about $2–2.80, H100 about $3.80–4.30 an hour |

Prices change often; check the provider's pricing page. Billing runs until you **terminate**
the pod, and a stopped pod still pays for its disk. A full test (setup, model download, load
test) takes about 2–3 hours on one RTX 4090: roughly $1–3.

## Step 1: a Tailscale key for the pod

On your own computer, in the Tailscale admin page, open **Settings → Keys → Generate auth key**.
Turn on **Ephemeral** (the pod disappears from your network when it is deleted) and
**Pre-approved** if your tailnet needs device approval. Copy the key and keep it private.

## Step 2: create the pod

In the RunPod console choose **Pods → Deploy**:

- GPU: **RTX 4090** (24 GB). Community Cloud is the cheapest; Secure Cloud is more reliable.
- Template: **Runpod PyTorch** (any recent CUDA 12 version).
- **Container disk: 50 GB** (vLLM and the model need room). A volume is not needed for a test.
- Ports: leave the list as it is. vLLM is never opened to the internet; Tailscale carries it.

Deploy, then open **Connect → Web terminal** (or SSH).

## Step 3: install vLLM and Tailscale in the pod

```sh
python3 -m venv /root/vllm
/root/vllm/bin/pip install vllm
source /root/vllm/bin/activate
nvidia-smi
```

A plain `pip install vllm` fails on recent templates with "externally-managed-environment";
the virtual environment avoids that.

A pod is a container without a full system, so Tailscale runs in "userspace" mode, and
connections from your tailnet reach programs listening on `127.0.0.1` inside the pod:

```sh
curl -fsSL https://tailscale.com/install.sh | sh
(tailscaled --tun=userspace-networking --state=mem: > /tmp/tailscaled.log 2>&1 &)
tailscale up --authkey='<the auth key>' --hostname=gpu-pod
```

## Step 4: start the model

24 GB fits an 8-billion-parameter model with a long context. Use the engine key of
[GPU worker, Step 4](../gpu-worker/#step-4-start-vllm):

```sh
export VLLM_API_KEY='<engine key>'
vllm serve Qwen/Qwen3-8B --served-model-name gpu-qwen \
  --host 127.0.0.1 --port 8000 \
  --max-model-len 16384 --gpu-memory-utilization 0.90 \
  --enable-auto-tool-choice --tool-call-parser hermes \
  --reasoning-parser qwen3
```

`--reasoning-parser qwen3` returns Qwen3's thinking as `reasoning_content`; give the model the
`reasoning` capability on the server ([Thinking models](../models/#thinking-models)).

## Step 5: register it

On the server, the steps of [GPU worker, Step 5](../gpu-worker/#step-5-let-the-server-accept-workers)
apply unchanged; `allowed_base_urls` must cover `http://gpu-pod.<your tailnet>.ts.net:8000/v1`,
and give the model `max_context = 16384`. Each pod needs **its own worker token**: make one with
`openssl rand -hex 32` and add it to `cluster.workers.tokens` next to the others,
comma-separated (`'<token of gpu-pc>,<token of gpu-pod>'`), then restart the server.

In a second web terminal of the pod, save the worker script of
[GPU worker, Step 6](../gpu-worker/#step-6-run-the-worker-script-on-the-gpu-machine) as
`/root/manthan-worker.sh` and run it. The pod's web terminal cuts long pastes: copy the script in
pieces as in [When the terminal cuts long pastes](../gpu-worker/#when-the-terminal-cuts-long-pastes).
Inside the pod vLLM listens on `127.0.0.1`, so set
`LOCAL_URL`:

```sh
chmod +x /root/manthan-worker.sh
SERVER_URL='https://your-server.example' \
WORKER_TOKEN='<worker token>' WORKER_NAME='gpu-pod' \
WORKER_URL='http://gpu-pod.<tailnet>.ts.net:8000/v1' \
LOCAL_URL='http://127.0.0.1:8000' MODELS='gpu-qwen' \
/root/manthan-worker.sh
```

Check it serves and load-test it as in [GPU worker, Steps 7 and 8](../gpu-worker/#step-7-check-that-it-serves).

## Step 6: switch it off

1. Copy the load-test output.
2. Stop the worker script (Ctrl-C). Within `ops.workers.heartbeat_timeout` the server stops
   sending requests to it. Remove it from the list with `DELETE /admin/workers/{worker_id}` if
   you will not use it again.
3. **Terminate** the pod in the RunPod console. A stopped pod still charges for its disk; a
   terminated one charges nothing. The ephemeral Tailscale key removes the pod from your
   tailnet by itself.

With $0.34–0.89 an hour, $7 of credit covers about 8–20 hours of an RTX 4090.

**Not recommended: the public proxy.** RunPod can publish a port at
`https://<pod id>-8000.proxy.runpod.net`. That skips Tailscale, but vLLM is then on the
internet, protected only by its key. If you use it for a short test, start vLLM with
`--host 0.0.0.0`, add port 8000 to the pod's HTTP ports, put that host in
`cluster.workers.allowed_base_urls`, and terminate the pod right after.
