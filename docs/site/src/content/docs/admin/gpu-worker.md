---
title: GPU worker (NVIDIA)
description: Run models on an NVIDIA graphics card, on your own Windows or Linux PC, and let it register itself with Manthan Server over Tailscale.
sidebar:
  order: 20
---

Manthan Server can send a model's requests to other machines that run
[vLLM](https://docs.vllm.ai) (or [SGLang](https://docs.sglang.ai), see
[SGLang worker](../gpu-sglang/)), fast engines for NVIDIA graphics cards. The server stays
where it is (accounts, keys, quotas, the console). The GPU machine only runs the model.

```
people ──► Manthan Server ──(Tailscale, private)──► GPU machine running vLLM
                 ▲                                          │
                 └──── registration and heartbeats ◄────────┘
```

The GPU machine **registers** itself with a worker token and then sends a **heartbeat** every
few seconds with its load (requests running and waiting, how full its KV cache is, which LoRA
adapters it has). The server routes requests only to workers it heard from recently, so a PC
that is switched off simply drops out. With several workers the load is spread over them:
[Several GPUs](../gpu-many-workers/). To rent a GPU instead of using your own, see
[GPU in the cloud (RunPod)](../gpu-runpod/).

## What you need

| | Laptop | Desktop |
|---|---|---|
| Graphics card | NVIDIA RTX 3060 Laptop, **6 GB** | NVIDIA RTX 3060, **12 GB** (any RTX 20-series or newer works) |
| Memory (RAM) | 16 GB | 32 GB |
| Free disk | 30 GB | 60 GB |
| System | Windows 10/11 with WSL2, or Linux | the same |
| Network | [Tailscale](https://tailscale.com) on the GPU machine and the server (the free plan is enough) | |

Check your card first. On Windows open a Command Prompt, on Linux a terminal:

```sh
nvidia-smi
```

The `Memory-Usage` column shows the total: `0MiB / 6144MiB` is 6 GB, `0MiB / 12288MiB` is 12 GB.
The top right shows the highest CUDA version the driver supports; it must be 12.1 or newer.

## Pick a model for your card

vLLM keeps the whole model in video memory, plus room for the conversations it is serving
(the "KV cache"). More free memory means more people at once and longer chats.

| Card | Model | `--max-model-len` | `--gpu-memory-utilization` |
|---|---|---|---|
| RTX 3060 Laptop, 6 GB | `Qwen/Qwen3-1.7B` | 4096 | 0.85 |
| RTX 3060, 12 GB | `Qwen/Qwen3-4B` | 8192 | 0.90 |
| RTX 3060, 12 GB, more context | `Qwen/Qwen2.5-7B-Instruct-AWQ` (4-bit) | 8192 | 0.90 |
| 24 GB (RTX 3090/4090) | `Qwen/Qwen3-8B` | 16384 | 0.90 |

These are examples that fit; any model vLLM supports works. Check the model's licence before
you offer it to other people. If vLLM stops with "out of memory", take the next smaller model
or lower `--max-model-len`. A laptop GPU also needs the laptop on mains power and the
NVIDIA GPU selected for WSL (it is, when `nvidia-smi` works inside Ubuntu).

## Step 1: prepare the GPU machine

### On Windows (WSL2)

1. Install the latest NVIDIA driver for your card from nvidia.com (Game Ready or Studio).
   Do **not** install a separate Linux driver inside WSL: the Windows driver serves both.
2. Open PowerShell **as administrator** and run:

   ```powershell
   wsl --install -d Ubuntu
   ```

   Restart when asked, then open **Ubuntu** from the Start menu and create a Linux user.
3. Turn on systemd in Ubuntu (Tailscale needs it):

   ```sh
   printf '[boot]\nsystemd=true\n' | sudo tee /etc/wsl.conf
   ```

   In PowerShell run `wsl --shutdown`, then open Ubuntu again.
4. In Ubuntu, check the card is visible: `nvidia-smi`.

Every command below runs **inside Ubuntu**.

### On Linux

Install the NVIDIA driver from your distribution (for Ubuntu: `sudo ubuntu-drivers install`),
reboot, and check `nvidia-smi`.

## Step 2: install vLLM

```sh
sudo apt update && sudo apt install -y python3-venv python3-pip
python3 -m venv ~/vllm
source ~/vllm/bin/activate
pip install --upgrade pip
pip install vllm
```

This downloads several gigabytes. Run `source ~/vllm/bin/activate` again in every new terminal.

## Step 3: join the private network

Install Tailscale on the GPU machine and sign in with the **same Tailscale account** as the
machine that runs Manthan Server:

```sh
curl -fsSL https://tailscale.com/install.sh | sh
sudo tailscale up
tailscale ip -4
```

The last command prints the machine's private address (it starts with `100.`). In the
Tailscale admin page you can also see its name, for example `gpu-pc`.

## Step 4: start vLLM

Choose the names first; they appear in several places and must match:

| Name | Example | Where it goes |
|---|---|---|
| Model name | `gpu-qwen` | `--served-model-name` here, `name` in `manthan.toml`, `MODELS` of the worker script |
| Engine key | 64 hex characters | `--api-key` here, `cluster.workers.engine_key` on the server |
| Worker token | 64 hex characters | `cluster.workers.tokens` on the server, `WORKER_TOKEN` of the worker script |

Make the two secrets (run it twice, keep both outputs private):

```sh
openssl rand -hex 32
```

Start vLLM, listening **only** on the private Tailscale address (the 6 GB example; use the
row of the table that fits your card):

```sh
source ~/vllm/bin/activate
export VLLM_API_KEY='<engine key>'
vllm serve Qwen/Qwen3-1.7B \
  --served-model-name gpu-qwen \
  --host "$(tailscale ip -4)" --port 8000 \
  --max-model-len 4096 --gpu-memory-utilization 0.85 \
  --enable-auto-tool-choice --tool-call-parser hermes
```

- vLLM reads the key from `VLLM_API_KEY`, so it is not visible in the process list.
- `--enable-auto-tool-choice --tool-call-parser hermes` lets Qwen models call tools, which the
  `manthan` coding agent needs. Llama 3.x uses `llama3_json`, Mistral `mistral`. When a model
  writes tool calls as plain text anyway, Manthan can read them (Step 5, `tool_call_format`).
- Qwen3 and other thinking models: add `--reasoning-parser qwen3` (`deepseek_r1` for
  DeepSeek-R1), so vLLM returns the thinking as `reasoning_content`. Without it Manthan moves a
  leading `<think>…</think>` block out of `content` itself (flag `api.think_tag_split`). Give
  the model the `reasoning` capability in Step 5 ([Thinking models](../models/#thinking-models)).
- The first start downloads the model. Wait for `Application startup complete`.

Check it on the GPU machine:

```sh
curl -s "http://$(tailscale ip -4):8000/v1/models" -H "Authorization: Bearer $VLLM_API_KEY"
```

## Step 5: let the server accept workers

On the machine that runs Manthan Server:

1. Find the GPU machine's Tailscale name. In the Tailscale admin page it looks like
   `gpu-pc.<tailnet>.ts.net`, where `<tailnet>` is the name of your tailnet. Check it is reachable:

   ```sh
   curl -s http://gpu-pc.<tailnet>.ts.net:8000/v1/models -H "Authorization: Bearer <engine key>"
   ```

2. Allow addresses in `manthan.toml`. The server never connects to a worker address that is
   not on this list:

   ```toml
   [cluster.workers]
   allowed_base_urls = ["http://*.<tailnet>.ts.net:8000/v1"]
   ```

   Optional, and recommended when the server is public: accept worker calls only from the
   tailnet, so that `/internal/workers/*` answers `404` to anyone on the internet, even with a
   guessed token:

   ```toml
   [cluster.workers]
   allowed_base_urls = ["http://*.<tailnet>.ts.net:8000/v1"]
   allowed_networks = ["100.64.0.0/10", "fd7a:115c:a1e0::/48"]
   ```

   The worker must then reach the server over the tailnet too (its Tailscale address or name),
   not through the public URL. Wrong worker tokens are counted in
   `manthan_worker_auth_failures_total` and logged with the address; the flag
   `ops.workers.token_failures_per_ip` (default `0`, off) locks an address out for 15 minutes
   after that many wrong tokens. `manthan-server doctor` warns when an `http://` entry names a
   host outside the tailnet and private networks.

3. Give the server the two secrets through its environment (service file or shell), never in
   `manthan.toml`:

   ```sh
   export MANTHAN_CLUSTER__WORKERS__TOKENS='<worker token>'
   export MANTHAN_CLUSTER__WORKERS__ENGINE_KEY='<engine key>'
   ```

   **One worker token per worker.** Two machines that share a token are refused
   (`409 already_exists`), so make a new token with `openssl rand -hex 32` for each GPU machine
   and list them all, separated by commas:

   ```sh
   export MANTHAN_CLUSTER__WORKERS__TOKENS='<token of gpu-pc>,<token of gpu-pod>'
   ```

   Or keep them in a file that only the server's user can read, again comma-separated on one
   line, and point `cluster.workers.tokens_file` (`MANTHAN_CLUSTER__WORKERS__TOKENS_FILE`) at
   it:

   ```sh
   printf '%s' '<token of gpu-pc>,<token of gpu-pod>' > /etc/manthan/worker-tokens
   chmod 600 /etc/manthan/worker-tokens
   ```

   Adding a worker later means adding its token to the list and restarting the server.
4. Add the model. No `url` and no `path`: the registered workers serve it.

   ```toml
   [[models]]
   name = "gpu-qwen"
   display_name = "Qwen3 on the GPU PC"
   backend = "openai_compat"
   engine = "vllm"
   capabilities = ["chat", "completions", "tools"]  # add "reasoning" for a thinking model
   max_context = 4096
   max_output_tokens = 2048
   parallel = 8                 # requests one worker runs at once, unless it reports its own
   tool_call_format = "hermes"  # how Qwen writes tool calls, when vLLM leaves them as text
   ```

   `max_context` should match `--max-model-len`. Models with `engine = "vllm"` also get the
   `json_schema` capability, so `response_format` with a JSON schema works.
5. Restart Manthan Server, then in the console open **Settings → Feature flags** and turn on
   `ops.workers.registration` (or `manthan-server flags set ops.workers.registration true`).

## Step 6: run the worker script on the GPU machine

vLLM does not register itself, so a small script does it: it registers, then sends a heartbeat
with the load it reads from vLLM's `/metrics`. Save it as `~/manthan-worker.sh` (the same script ships in the worker container images, which also read
secrets from files; see [Docker images](../../deploy/docker/)):

```sh
#!/bin/sh
# Registers a vLLM or SGLang server with Manthan Server and keeps it registered.
set -eu
: "${SERVER_URL:?the address of Manthan Server}" "${WORKER_TOKEN:?}" "${WORKER_NAME:?}"
: "${WORKER_URL:?the address the server uses to reach this engine, ending in /v1}" "${MODELS:?}"
ENGINE="${ENGINE:-vllm}"            # vllm or sglang
LOCAL_URL="${LOCAL_URL:-http://$(tailscale ip -4):8000}"
LORAS="${LORAS:-}"                  # LoRA adapter names, comma separated

list() { printf '%s' "$1" | awk -v RS=',' 'BEGIN{printf "["} {gsub(/^[ \n]+|[ \n]+$/,"")} length {printf "%s\"%s\"", (n++ ? "," : ""), $0} END{printf "]"}'; }
metric() { printf '%s\n' "$METRICS" | awk -v name="$1" 'index($0, name) == 1 {sum += $NF} END {printf "%g", sum}'; }

while :; do
  ANSWER=$(curl -fsS -X POST "$SERVER_URL/internal/workers/register" \
    -H "Authorization: Bearer $WORKER_TOKEN" -H 'Content-Type: application/json' \
    -d "{\"name\":\"$WORKER_NAME\",\"engine\":\"$ENGINE\",\"base_url\":\"$WORKER_URL\",\"models\":$(list "$MODELS")}") \
    || { echo "registration failed, trying again in 10 s" >&2; sleep 10; continue; }
  ID=$(printf '%s' "$ANSWER" | sed -n 's/.*"worker_id":"\([^"]*\)".*/\1/p')
  EVERY=$(printf '%s' "$ANSWER" | sed -n 's/.*"heartbeat_interval_secs":\([0-9]*\).*/\1/p')
  echo "registered as $ID, heartbeat every ${EVERY:-10} s"
  while :; do
    sleep "${EVERY:-10}"
    METRICS=$(curl -fsS "$LOCAL_URL/metrics" 2>/dev/null || true)
    if [ "$ENGINE" = sglang ]; then
      RUN=$(metric 'sglang:num_running_reqs'); WAIT=$(metric 'sglang:num_queue_reqs'); KV=$(metric 'sglang:token_usage')
    else
      RUN=$(metric 'vllm:num_requests_running'); WAIT=$(metric 'vllm:num_requests_waiting'); KV=$(metric 'vllm:kv_cache_usage_perc')
    fi
    STATUS=ready
    curl -fsS "$LOCAL_URL/health" >/dev/null 2>&1 || STATUS=down
    BODY="{\"worker_id\":\"$ID\",\"status\":\"$STATUS\",\"models\":$(list "$MODELS"),\"active\":${RUN%.*},\"queued\":${WAIT%.*},\"kv_cache_usage\":$KV,\"loras\":$(list "$LORAS")}"
    CODE=$(curl -s -o /dev/null -w '%{http_code}' -X POST "$SERVER_URL/internal/workers/heartbeat" \
      -H "Authorization: Bearer $WORKER_TOKEN" -H 'Content-Type: application/json' -d "$BODY")
    [ "$CODE" = 204 ] || { echo "heartbeat answered $CODE, registering again" >&2; break; }
  done
done
```

Run it in a second terminal (or as a systemd service) with your values:

```sh
chmod +x ~/manthan-worker.sh
SERVER_URL='https://your-server.example' \
WORKER_TOKEN='<worker token>' \
WORKER_NAME='gpu-pc' \
WORKER_URL='http://gpu-pc.<tailnet>.ts.net:8000/v1' \
MODELS='gpu-qwen' \
~/manthan-worker.sh
```

It prints `registered as wrk_…`. Metric names differ a little between engine versions: if
`active` stays 0 under load, look at `curl -s $LOCAL_URL/metrics` and adjust the names in the
script. Older vLLM versions call the KV metric `vllm:gpu_cache_usage_perc`.

### When the terminal cuts long pastes

Some web terminals (RunPod, Vast.ai, cloud consoles) drop part of a long paste, so the script
arrives broken. Copy it over in short pieces instead:

1. On your own computer, where the script is saved, turn it into base64 and split it into
   pieces of 1,000 characters:

   ```sh
   base64 < manthan-worker.sh | tr -d '\n' | fold -w 1000 > pieces.txt
   wc -l pieces.txt
   ```

2. In the GPU machine's terminal, append each line of `pieces.txt` in turn, one paste each:

   ```sh
   printf '%s' '<line 1 of pieces.txt>' >> /tmp/worker.b64
   printf '%s' '<line 2 of pieces.txt>' >> /tmp/worker.b64
   ```

3. Decode it and check it arrived whole (both commands print the same checksum):

   ```sh
   base64 -d /tmp/worker.b64 > ~/manthan-worker.sh && chmod +x ~/manthan-worker.sh
   sha256sum ~/manthan-worker.sh        # on the GPU machine
   shasum -a 256 manthan-worker.sh      # on your computer (macOS); sha256sum on Linux
   ```

If the machine has SSH, `scp manthan-worker.sh root@<machine>:` avoids pasting altogether, and
a machine that can reach a web server you control can fetch the file with `curl -fsSLO`.

## Step 7: check that it serves

1. Open **Models → Workers** in the console ([Workers page](../workers/)): the worker shows
   as **Ready** with a heartbeat a few seconds old. Or list the workers with an admin's access
   token in `ADMIN_TOKEN`:

   ```sh
   curl -s "$SERVER_URL/admin/workers" -H "Authorization: Bearer $ADMIN_TOKEN"
   ```

   `gpu-pc` is there with `"status": "ready"`, `"routable": true` and its load.
2. Send a request with any API key (`SERVER_URL` and `API_KEY` are your own shell variables):

   ```sh
   curl -s "$SERVER_URL/v1/chat/completions" \
     -H "Authorization: Bearer $API_KEY" -H 'Content-Type: application/json' \
     -d '{"model":"gpu-qwen","messages":[{"role":"user","content":"Say hello"}]}'
   ```

   With the CLI: `manthan --model manthan/gpu-qwen`.
3. Stop the worker script: after `ops.workers.heartbeat_timeout` (30 s by default) the worker
   shows `down` and requests answer `503 model_unavailable` with `Retry-After`. Start it again
   and it registers again.

## Step 8: load test (many people at once)

[`oha`](https://github.com/hatoo/oha) sends many requests at the same time. On the server
machine (`brew install oha` on a Mac):

```sh
oha -c 50 -n 200 \
  -m POST -H "Authorization: Bearer $API_KEY" -H 'Content-Type: application/json' \
  -d '{"model":"gpu-qwen","max_tokens":128,"messages":[{"role":"user","content":"Write two sentences about rivers."}]}' \
  "$SERVER_URL/v1/chat/completions"
```

- `-c 50` is 50 requests at once, `-n 200` the total.
- Read **Success rate** (should be 100 %) and the latency percentiles. Watch `nvidia-smi` on the
  GPU machine while it runs.
- `rate_limit_exceeded` or `concurrency_limit_exceeded` come from the API key's plan, not the
  GPU: use a key whose plan allows 50 concurrent requests for the test.

## Without registration: one fixed machine

For a single GPU machine that never moves you can skip the script: give the model a `url`
and the key in an environment variable named by `api_key_env`:

```toml
[[models]]
name = "gpu-qwen"
backend = "openai_compat"
engine = "vllm"
url = "http://gpu-pc.<tailnet>.ts.net:8000/v1"
api_key_env = "GPU_WORKER_KEY"
capabilities = ["chat", "completions", "tools"]
max_context = 4096
```

Do not start that variable's name with `MANTHAN_`: the server reads every `MANTHAN_*` variable
as a setting and refuses to start on an unknown one. Without registration there are no
heartbeats, so the server only notices the machine is gone when a request fails.

## vLLM on the server machine itself

On a Linux server with an NVIDIA card, Manthan can start vLLM itself, like `llama-server`:
give the model `engine = "vllm"` and a `path` (a model directory under `backends.models_dir`,
or a Hugging Face repo id), and no `url`. Manthan picks a free local port, passes the key in
the environment, sets `--served-model-name`, `--max-model-len` (`max_context`) and
`--max-num-seqs` (`parallel`), restarts it when it crashes, and stops it with the server. Its
binary and extra arguments are the `backends.vllm.*` settings
([Settings](../../reference/settings/)).

## Troubleshooting

- **`nvidia-smi` not found in WSL:** update the Windows NVIDIA driver and run `wsl --update`.
- **`CUDA out of memory`:** smaller model, lower `--max-model-len`, or `--gpu-memory-utilization 0.80`.
- **`503 model_unavailable`:** list the workers (Step 7.1). No worker: check the script
  runs and `ops.workers.registration` is on. A worker that is `down`: its heartbeats stopped.
  A worker that is `ready`: check Step 5.1 from the server machine, that the engine key matches
  `VLLM_API_KEY`, and that `--served-model-name` and `MODELS` equal the model's `name`.
- **Registration answers `400 invalid_body` on `base_url`:** `WORKER_URL` is not covered by
  `cluster.workers.allowed_base_urls` (scheme, host, port and path must all match).
- **Registration answers `401`:** `WORKER_TOKEN` is not one of `cluster.workers.tokens`.
- **`409 already_exists`:** two machines use one token; give each worker its own and list them
  all in `cluster.workers.tokens`, comma-separated (Step 5).
- **The answer starts with `<think>` in `content`:** vLLM runs without `--reasoning-parser` and
  `api.think_tag_split` is off. Turn the flag on or restart vLLM with the parser (Step 4).
- **Tools are not called:** start vLLM with the tool-call flags from Step 4 and list `tools` in
  the model's `capabilities`.
