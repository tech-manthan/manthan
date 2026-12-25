---
title: SGLang worker
description: Use SGLang instead of vLLM on a GPU worker, or let Manthan start SGLang itself.
sidebar:
  order: 23
---

[SGLang](https://docs.sglang.ai) is another fast engine for NVIDIA cards, with a strong prefix
cache (RadixAttention). Everything in [GPU worker (NVIDIA)](../gpu-worker/) applies; only the
install, the start command and two settings differ.

## Install

In the GPU machine's Linux (or WSL2 Ubuntu):

```sh
python3 -m venv ~/sglang
source ~/sglang/bin/activate
pip install --upgrade pip
pip install "sglang[all]"
```

Check the SGLang install guide for the version that matches your CUDA driver.

## Start it

SGLang takes its key only as an argument. To keep it out of the process list, put it in a
private config file:

```sh
umask 077
printf 'api-key: "%s"\n' '<engine key>' > ~/sglang-key.yaml
python3 -m sglang.launch_server \
  --config ~/sglang-key.yaml \
  --model-path Qwen/Qwen3-4B --served-model-name gpu-qwen \
  --host "$(tailscale ip -4)" --port 8000 \
  --context-length 8192 --mem-fraction-static 0.85 \
  --enable-metrics --tool-call-parser qwen25
```

- `--enable-metrics` gives the worker script the load numbers.
- `--tool-call-parser` makes SGLang return OpenAI tool calls itself; without it Manthan reads
  them from the text when the model's `tool_call_format` is set.
- For a 6 GB card use `Qwen/Qwen3-1.7B` with `--context-length 4096`.

## Register it

In `manthan.toml`, the model says `engine = "sglang"`:

```toml
[[models]]
name = "gpu-qwen"
backend = "openai_compat"
engine = "sglang"
capabilities = ["chat", "completions", "tools"]
max_context = 8192
tool_call_format = "qwen"
```

Run the worker script with `ENGINE=sglang`. It reads `sglang:num_running_reqs`,
`sglang:num_queue_reqs` and `sglang:token_usage`; if your SGLang version names them
differently, `curl -s http://<address>:8000/metrics` shows the names to put in the script.

vLLM and SGLang workers can serve the same model name side by side.

## SGLang on the server machine itself

On a Linux server with an NVIDIA card, give the model `engine = "sglang"`, a `path` (a model
directory under `backends.models_dir` or a Hugging Face repo id) and no `url`. Manthan starts
`python3 -m sglang.launch_server` on a free local port with its key in a private config file,
`--served-model-name`, `--context-length` (`max_context`), `--max-running-requests`
(`parallel`) and `--enable-metrics`, and restarts it when it crashes. `backends.sglang.binary`
names the Python that has SGLang installed.
