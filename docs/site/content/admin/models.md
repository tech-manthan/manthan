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
  × 1.2 plus the context cache, or `memory_estimate_mb` if you set it.
- **Slots and queue**: `parallel` requests run at once per model; others wait in a queue of at
  most `ops.queue.max_depth` (default 16) for at most `ops.queue.max_wait` (default 120 s).
  Within a priority class users are served in turn (`ops.queue.fair_share`).

## The Models page

**Models** in the admin console lists each model with its state (`unloaded`, `loading`,
`ready`, `unloading`, `error`, `disabled`), slots and queue. Per model you can:

- **Load** / **Unload** it now.
- **Enable** / **Disable** it. A disabled model and its aliases disappear from `/v1/models` and
  answer `model_not_found`; requests already running finish.
- **Delete** it, if it was added in the console or through the catalog (`source: admin`).

Load mode, idle unload, allowed plans and context cap are per-model flags:
`models.<name>.load_mode`, `.idle_unload`, `.allowed_plans`, `.max_context` (and `.enabled`).
Change them on **Flags** (search for `models.<name>`), with
`manthan-server --config <config> flags set models.<name>.idle_unload 0s`, or in `[flags]`:

```toml
[flags.models."my-model"]      # example model name
load_mode = "always"
```

Models from `manthan.toml` (`source: config`) keep their file settings (path, context size,
slots) in the config; edit it and restart to change those.

The **Dashboard** shows models at work and the health checks.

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
`json_schema`. Requests that need a missing one are refused. Vision models need a projector
(`mmproj_path`). The flags `features.tools`, `features.json_schema`, `features.vision`,
`features.embeddings`, `features.legacy_completions` and `features.reasoning_content` turn
those features on or off for everyone, or for some roles, plans or users.

## Checksums

If a model has a `sha256`, the server checks the file before loading it (config
`backends.verify_checksums`: `load` by default, or `startup` or `off`). `doctor` checks every file
too (`--skip checksums` to skip the slow part).

## Other backends

A config model may use `backend = "openai_compat"` with a `url` and an `api_key_env` naming the
environment variable that holds the upstream key. Such models can only be defined in
`manthan.toml`, never through the console or the API.
