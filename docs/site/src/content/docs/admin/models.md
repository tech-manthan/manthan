---
title: Models
description: Load and unload models, fit them in memory, give them aliases and choose which plans may use them.
sidebar:
  order: 4
---

This page shows how to run models well once they are registered. To add one, see
[Add your first model](../../getting-started/add-a-model/).

## How models run

Each loaded model is one `llama-server` process that Manthan starts, on a loopback port, with a
fresh random key. Manthan builds every request to it itself; clients never reach it directly.

- **Load mode** (`load_mode`): `on_demand` (default) loads on the first request and unloads
  after `idle_unload` (default `10m`; `0s` = never) without requests. `always` loads at start
  and stays.
- **Memory budget**: the flag `models.memory_budget_mb` (default 9216) caps the estimated memory
  of all loaded models. Loading one more evicts the least recently used `on_demand` model, but
  never one loaded less than `models.min_resident` (default 60 s) ago. If nothing can be evicted,
  the request gets `503 model_unavailable` with `Retry-After`. A model's estimate is its file size
  × 1.2 plus the context cache, or `memory_estimate_mb` if you set it. The context cache is
  for `ctx_size × parallel` tokens: about 1 GB per 8192 tokens per slot.
- **Context window**: `ctx_size` is what **one** request may use (prompt and answer together).
  Each of the `parallel` slots gets the whole window, so a model with `ctx_size = 8192` and
  `parallel = 2` reserves a cache for 16384 tokens. To save memory, lower `parallel` or
  `ctx_size`, or quantise the cache with `cache_type_k` / `cache_type_v`.
- **Slots and queue**: `parallel` requests run at once per model; others wait in a queue of at
  most `ops.queue.max_depth` (default 16) for at most `ops.queue.max_wait` (default 120 s).
  Within a priority class users are served in turn (`ops.queue.fair_share`).

## The Models page

**Models** → **On this server** in the admin console shows the memory the loaded models take
against `models.memory_budget_mb`, and a card for each model with its state (not loaded,
loading, ready, unloading, failed, off), context size, parallel slots, queue and the time it
was loaded. It refreshes every few seconds. Per model you can:

- **Load** / **Unload** it now. Unloading asks first; tick **Stop requests that are running**
  to unload without waiting for them.
- Turn **Apps can use it** on or off. A model that is off, and its aliases, disappear from
  `/v1/models` and answer `model_not_found`; requests already running finish.
- **Keep loaded** (load mode `always`) or let it load on first use and unload when idle.
- **Remove** it, if it was added in the console or through the catalog (`source: admin`).

When a model fails to start, its card turns into a notice with the last lines of the
`llama-server` log, what usually helps, and **Load it again**.

**Add a model** registers a GGUF file that is already on the server machine (path, context
size, capabilities, load mode). **Aliases** lists config aliases (read only) and lets you add,
change and remove your own; an alias cannot have the name of a model.

Load mode, idle unload, allowed plans and context cap are per-model flags:
`models.<name>.load_mode`, `.idle_unload`, `.allowed_plans`, `.max_context` (and `.enabled`).
Change them on **Settings** → **Feature flags** (search for `models.<name>`), with
`manthan-server --config <config> flags set models.<name>.idle_unload 0s`, or in `[flags]`:

```toml
[flags.models."my-model"]      # example model name
load_mode = "always"
```

Models from `manthan.toml` (`source: config`) keep their file settings (path, context size,
slots) in the config; edit it and restart to change those.

The **Overview** shows models at work and the health checks.

## Who may use a model

A person may use a model only if both hold:

1. the model is in their plan's `allowed_models` (`["*"]` = all), and
2. their plan is in the model's `allowed_plans` (flag `models.<name>.allowed_plans`, default
   `["*"]`).

Otherwise the request gets `403 model_not_allowed`, and the model is not listed for them.

## Aliases

An alias is another name for a model, for example a stable name like `team-default` that you
can point at a newer model later. Set aliases at the bottom of **Models** (**Set alias**), or
with `aliases = [...]` in a config model. `/v1/models` lists aliases too (flag
`models.list_aliases`), and responses say which model answered in `x-manthan-model`.

## Capabilities

`capabilities` says what a model can do: `chat`, `completions`, `embeddings`, `tools`, `vision`,
`json_schema`, `reasoning`. Requests that need a missing one are refused. Vision models need a projector
(`mmproj_path`). The flags `features.tools`, `features.json_schema`, `features.vision`,
`features.embeddings`, `features.legacy_completions` and `features.reasoning_content` turn
those features on or off for everyone, or for some roles, plans or users.

### Thinking models

Give a thinking model (Qwen3, DeepSeek-R1 and similar) the `reasoning` capability (**Thinking** in
**Add a model**). `/v1/models` then lists it, so clients know the model can think. The `manthan`
CLI sends a reasoning effort only to such models: `/thinking low`, `/thinking medium` or
`/thinking high` adds `reasoning_effort` to its requests, `/thinking default` leaves it out.

The server passes `reasoning_effort` to the engine unchanged. What happens next depends on the
engine and the model's chat template, not on Manthan:

| Engine | What it does with `reasoning_effort` |
|---|---|
| llama.cpp `llama-server` | Builds that support gpt-oss hand it to the chat template; other templates, such as Qwen3's, ignore it. Thinking text comes back separated as `reasoning_content`. |
| vLLM | Hands it to models whose template reads it (gpt-oss). Qwen3 ignores it. Thinking is separated only with `--reasoning-parser` (`qwen3`, `deepseek_r1`, …). |
| SGLang | As vLLM: the template decides; `--reasoning-parser` separates the thinking. |
| Any other OpenAI-compatible server | Whatever that server does; OpenAI itself honours it for its reasoning models. |

Qwen3 is switched off thinking with `chat_template_kwargs: {"enable_thinking": false}`, but
the server never passes `chat_template_kwargs` from clients (it could change how the engine
builds prompts), so on Manthan a Qwen3 model thinks whenever its template does. With the original Qwen3
releases (not the 2507 ones), `/no_think` at the end of the user message skips the thinking.

When an OpenAI-compatible engine (a remote server, a vLLM or SGLang sidecar, or a GPU worker)
runs without a reasoning parser, it leaves the thinking as `<think>…</think>` at the start of
`content`. The server moves that block to `reasoning_content` itself, streamed or not, also when
the answer stops at its length limit before `</think>` (flag `api.think_tag_split`, on by
default). Answers that already carry `reasoning_content` are not touched, and llama-server
separates thinking on its own. `features.reasoning_content` decides whether clients see the
thinking at all.

## Checksums

If a model has a `sha256`, the server checks the file before loading it (config
`backends.verify_checksums`: `load` by default, or `startup` or `off`). `doctor` checks every file
too (`--skip checksums` to skip the slow part).

## Other backends

A config model may use `backend = "openai_compat"` with a `url` and an `api_key_env` naming the
environment variable that holds the upstream key. Such models can only be defined in
`manthan.toml`, never through the console or the API.
