# Two GPU workers through Manthan Server (2026-12-26)

Setup: two RunPod pods, one RTX 4090 each, vLLM serving `Qwen/Qwen3-8B` as `gpu-qwen`
(`--max-model-len 16384`, Hermes tool parser, later `--reasoning-parser qwen3`). Each pod joined the
tailnet in userspace mode and ran the worker script from the GPU worker guide, with its own worker
token. The server ran on the Mac from `main` with `[cluster.workers]` allowing both pod addresses,
and `gpu-qwen` as an `openai_compat` model with no url and no path (served by workers).

## Results

| Check | Result |
|---|---|
| Registration and heartbeats | both pods `ready`; both re-registered by themselves after each server restart |
| Chat through the server | answered by the GPUs |
| Full load: 128 at once for 90 s, each prompt different, 256 output tokens | 1,865 of 1,865 succeeded; 19.8 answers/s; about 5,060 generated tokens/s; latency p50 6.2 s, p95 8.4 s, max 8.9 s |
| Load split (`least_load`) | 60–64 running on pod 1, 64–68 on pod 2; KV cache 26–57 % used |
| Failover: worker script on pod 1 stopped during traffic | pod 1 marked `down` within seconds; 30 of 30 chats succeeded throughout, served by pod 2 |

The model's `parallel` was raised to 64 per worker for the full load (8 refused anything past 16
at once with two workers). The test account's plan limits were raised for the run and put back.

## Found during the run
- One worker token per worker: a second pod with the first pod's token gets 409 `already_exists`.
  Correct, but the guide should say so up front.
- vLLM without `--reasoning-parser qwen3` sends thinking as `<think>…</think>` inside the answer,
  and the CLI prints it raw. The server should split it off for any OpenAI-compatible engine.
- `/readyz` answers 503 `models` when a model is served only by workers (no url, no path): the
  readiness check treats it as not loadable.
- The web terminal of RunPod cuts long pastes; the guide needs a short way to get the worker
  script onto a pod.
- There is no console page for workers yet (request 213).
