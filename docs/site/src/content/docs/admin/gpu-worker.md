---
title: GPU worker (NVIDIA)
description: Run a model on an NVIDIA graphics card, on your own PC or a rented cloud GPU, and serve it through Manthan Server. Includes a load test.
sidebar:
  order: 20
---

Manthan Server can send a model's requests to another machine that runs
[vLLM](https://docs.vllm.ai), a fast engine for NVIDIA graphics cards. The server stays where
it is (accounts, keys, quotas, the console). The GPU machine only runs the model.

```
people ──► Manthan Server ──(private network)──► GPU machine running vLLM
```

This works today with the `openai_compat` backend: vLLM speaks the OpenAI API, so Manthan
treats it like any other remote model. Automatic worker registration, health checks and
cache-aware routing across several GPU machines come later and will be added to this page.

## What you need

| | Minimum | Better |
|---|---|---|
| Graphics card | NVIDIA, 4 GB of video memory, RTX 20-series or newer | 12–24 GB |
| Memory (RAM) | 16 GB | 32 GB |
| Free disk | 30 GB | 60 GB |
| System | Linux, or Windows 10/11 with WSL2 | Linux |
| Network | [Tailscale](https://tailscale.com) on both machines (free plan is enough) | |

Check your card's memory first. On Windows, open a Command Prompt; on Linux, a terminal:

```sh
nvidia-smi
```

The `Memory-Usage` column shows the total, for example `0MiB / 12288MiB` means 12 GB.

## Pick a model for your memory

vLLM keeps the whole model in video memory plus room for the conversations it is serving
(the "KV cache"). More free memory means more people at once and longer chats.

| Video memory | Example model | Context (`--max-model-len`) |
|---|---|---|
| 4 GB | `Qwen/Qwen3-0.6B` | 4096 |
| 6–8 GB | `Qwen/Qwen3-1.7B` | 4096 |
| 12 GB | `Qwen/Qwen3-4B` | 8192 |
| 24 GB (for example a rented RTX 4090) | `Qwen/Qwen3-8B` | 16384 |

These are examples. Any model vLLM supports works; check the model's licence before you
offer it to other people. If vLLM stops with "out of memory", pick the next smaller model or
lower `--max-model-len`.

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

## Step 4: start the model

Make a key that only Manthan Server will know:

```sh
openssl rand -hex 32
```

Copy the output. Then start vLLM, listening **only** on the private Tailscale address:

```sh
export VLLM_API_KEY='<the key you just made>'
vllm serve Qwen/Qwen3-0.6B \
  --served-model-name gpu-qwen \
  --host "$(tailscale ip -4)" --port 8000 \
  --api-key "$VLLM_API_KEY" \
  --max-model-len 4096 \
  --gpu-memory-utilization 0.85 \
  --enable-auto-tool-choice --tool-call-parser hermes
```

- `--served-model-name` must equal the `name` you give the model in Manthan (Step 5).
- `--enable-auto-tool-choice --tool-call-parser hermes` lets Qwen models call tools, which the
  `manthan` coding agent needs. Other model families use other parsers; see the vLLM docs.
- The first start downloads the model. Wait for `Application startup complete`.

Check it from the GPU machine:

```sh
curl -s "http://$(tailscale ip -4):8000/v1/models" -H "Authorization: Bearer $VLLM_API_KEY"
```

## Step 5: add it to Manthan Server

On the machine that runs Manthan Server:

1. Check the GPU machine is reachable (use its Tailscale name or `100.` address):

   ```sh
   curl -s http://gpu-pc:8000/v1/models -H "Authorization: Bearer <the key>"
   ```

2. Add the model to `manthan.toml`:

   ```toml
   [[models]]
   name = "gpu-qwen"
   display_name = "Qwen3 on the GPU PC"
   backend = "openai_compat"
   url = "http://gpu-pc:8000/v1"
   api_key_env = "GPU_WORKER_KEY"
   capabilities = ["chat", "completions", "tools"]
   max_context = 4096
   max_output_tokens = 2048
   ```

   `max_context` should match vLLM's `--max-model-len`.
3. Put the key in the environment variable named by `api_key_env` for the server process, for
   example in the service file or before starting it:

   ```sh
   export GPU_WORKER_KEY='<the key>'
   ```

   Never put the key itself in `manthan.toml`. Do not start the variable's name with `MANTHAN_`:
   the server reads every `MANTHAN_*` variable as a setting and refuses to start on an unknown one.
4. Restart Manthan Server. The model appears on the console's **Models** page. Choose which
   plans may use it there (see [Models](/docs/admin/models/#who-may-use-a-model)).
5. Try it with any API key:

   ```sh
   curl -s "$MANTHAN_URL/v1/chat/completions" \
     -H "Authorization: Bearer $MANTHAN_API_KEY" -H 'Content-Type: application/json' \
     -d '{"model":"gpu-qwen","messages":[{"role":"user","content":"Say hello"}]}'
   ```

   With the CLI: `manthan --model manthan/gpu-qwen`.

## Step 6: load test (many people at once)

[`oha`](https://github.com/hatoo/oha) sends many requests at the same time. On the server
machine (`brew install oha` on a Mac):

```sh
oha -c 50 -n 200 \
  -m POST -H "Authorization: Bearer $MANTHAN_API_KEY" -H 'Content-Type: application/json' \
  -d '{"model":"gpu-qwen","max_tokens":128,"messages":[{"role":"user","content":"Write two sentences about rivers."}]}' \
  "$MANTHAN_URL/v1/chat/completions"
```

- `-c 50` is 50 requests at once, `-n 200` the total.
- Read **Success rate** (should be 100 %) and the latency percentiles. Watch `nvidia-smi` on the
  GPU machine while it runs.
- Errors with code `rate_limited` or `quota_exceeded` come from the API key's plan, not the
  GPU: use a key whose plan allows 50 concurrent streams for the test.
- To test streaming, add `"stream":true` to the body; `oha` then measures the whole stream.

Save the output; it is the evidence for the load-test report.

## Rent a GPU instead

If you have no NVIDIA card, rent one for a few hours. Pick a machine with a ready-made
**PyTorch/CUDA** image and SSH access, then follow Steps 2–6 on it (it runs Linux, so skip
the WSL part). Install Tailscale on it the same way, so vLLM is never open to the internet.

| Provider | Good for | Typical price (late 2026) |
|---|---|---|
| [Vast.ai](https://vast.ai) | Cheapest; a marketplace of individual hosts | RTX 4090 about $0.40–0.60 an hour |
| [RunPod](https://www.runpod.io) | Easy start; "Community" (cheaper) or "Secure" cloud | RTX 4090 about $0.34 (Community) to $0.89 (Secure) an hour; L4 about $0.69 |
| [Lambda](https://lambda.ai) | Managed, reliable, bigger cards | A100 about $2–2.80, H100 about $3.80–4.30 an hour |

Prices change often; check the provider's own pricing page. Billing usually runs until you
**stop and delete** the machine, and storage may be charged while it is stopped. A full test
(setup, model download, load test) takes about 2–3 hours on one RTX 4090: roughly $1–3.

### RunPod step by step

1. **Tailscale key (on your own computer).** In the Tailscale admin page, open
   **Settings → Keys → Generate auth key**. Turn on **Ephemeral** (the machine disappears from
   your network when the pod is deleted) and copy the key. Keep it private.
2. **Create the pod.** In the RunPod console choose **Pods → Deploy**:
   - GPU: **RTX 4090** (24 GB). **Community Cloud** is the cheapest; Secure Cloud is more reliable.
   - Template: **Runpod PyTorch** (any recent CUDA 12 version).
   - **Container disk: 50 GB** (vLLM and the model need room). A volume is not needed for a test.
   - Leave the HTTP port list as it is; you will not open vLLM to the internet.
   - Deploy, then open **Connect → Web terminal** (or SSH).
3. **Install vLLM** in the pod (it already has Python and the NVIDIA driver):

   ```sh
   python3 -m venv /root/vllm
   /root/vllm/bin/pip install vllm
   source /root/vllm/bin/activate
   nvidia-smi
   ```

   A plain `pip install vllm` fails on recent templates with "externally-managed-environment";
   the virtual environment avoids that.

4. **Join Tailscale.** A pod is a container without a full system, so Tailscale runs in
   "userspace" mode. Connections from your network then reach programs listening on
   `127.0.0.1` inside the pod:

   ```sh
   curl -fsSL https://tailscale.com/install.sh | sh
   (tailscaled --tun=userspace-networking --state=mem: > /tmp/tailscaled.log 2>&1 &)
   tailscale up --authkey='<the auth key>' --hostname=gpu-pod
   ```

5. **Start the model** as in Step 4, with two changes: use `--host 127.0.0.1`, and a bigger
   model fits on 24 GB:

   ```sh
   export VLLM_API_KEY="$(openssl rand -hex 32)"; echo "$VLLM_API_KEY"
   vllm serve Qwen/Qwen3-8B --served-model-name gpu-qwen \
     --host 127.0.0.1 --port 8000 --api-key "$VLLM_API_KEY" \
     --max-model-len 16384 --gpu-memory-utilization 0.90 \
     --enable-auto-tool-choice --tool-call-parser hermes
   ```

6. **Connect Manthan** as in Step 5 with `url = "http://gpu-pod:8000/v1"` and
   `max_context = 16384`, then run the load test (Step 6).
7. **Finish:** copy the load-test output, then **Terminate** the pod in the console. A stopped
   pod still charges for its disk; a terminated one charges nothing.

With $0.34–0.89 an hour, $7 of credit covers about 8–20 hours of an RTX 4090.

**Simpler but public:** RunPod can also publish a port at
`https://<pod id>-8000.proxy.runpod.net`. That skips Tailscale, but vLLM is then on the
internet, protected only by its key. Use it only for a short test, with `--host 0.0.0.0` and
`8000` added to the pod's HTTP ports, and terminate the pod right after.

## Troubleshooting

- **`nvidia-smi` not found in WSL:** update the Windows NVIDIA driver and run `wsl --update`.
- **`CUDA out of memory`:** smaller model, lower `--max-model-len`, or `--gpu-memory-utilization 0.80`.
- **Manthan says the model is unavailable:** check Step 5.1 from the server machine, that the
  key in `GPU_WORKER_KEY` matches `VLLM_API_KEY`, and that `--served-model-name` equals
  the model's `name`.
- **Tools are not called:** start vLLM with the tool-call flags from Step 4 and list `tools` in
  the model's `capabilities`.
