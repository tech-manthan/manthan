---
title: Add your first model
description: Register a GGUF model with Manthan Server from a file, from Hugging Face, or from your local Ollama store.
sidebar:
  order: 6
---

By the end of this page the server will have a model it can serve at `/v1/chat/completions`.
Manthan runs GGUF model files with `llama-server`. You can give it a model in four ways:

| Way | Good for | Needs |
|---|---|---|
| [A `[[models]]` entry in the config](#from-a-file-in-the-config) | models you manage as files, set up once | a GGUF file under `backends.models_dir` |
| [The admin console's Models page](#from-a-file-in-the-admin-console) | adding a file without editing the config | a GGUF file under `backends.models_dir`, an admin account |
| [The model catalog (Hugging Face)](#from-hugging-face) | downloading a model | the flag `models.catalog.enabled`, outbound internet |
| [Ollama import](#from-ollama) | reusing a model you already pulled with Ollama | the flag `models.ollama.import_enabled` |

Pick a model that fits your memory. As a guide, a 4–8B model in 4-bit quantisation (`Q4_K_M`)
fits a 16 GB machine. The model names below (`my-model`) are examples; choose your own.

A model name is lower case: letters, digits, `.`, `_` and `-`, up to 64 characters. Clients
send it as `model`. The names `catalog` and `ollama` are reserved.

## From a file in the config

1. Put the `.gguf` file under the folder `backends.models_dir` points at (default `models`).
2. Add an entry to `manthan.toml`:

   ```toml
   [[models]]
   name = "my-model"                       # example name
   backend = "llama_server"
   path = "my-model-q4_k_m.gguf"           # relative to backends.models_dir
   sha256 = "<sha256 of the file>"         # optional; checked when the model loads
   capabilities = ["chat", "completions", "tools", "json_schema"]
   ctx_size = 8192                         # default 8192, shared by the parallel slots
   parallel = 2                            # default 2
   load_mode = "on_demand"                 # or "always"
   ```

3. Restart the server. Models from the config show as `source: config` in the admin console,
   which cannot change their file settings (edit the config instead).

Other keys of a model: `display_name`, `mmproj_path` (vision projector), `max_context`,
`max_output_tokens` (default 4096), `gpu_layers` (default `"all"`), `cache_type_k` /
`cache_type_v`, `jinja` (default `true`, needed for tool calls), `extra_args`, `idle_unload`
(default `10m`), `aliases`, `allowed_plans` (default all), `enabled`, `owned_by`. An embedding
model has `capabilities = ["embeddings"]` and a `pooling` value, and cannot also do chat.

To check the file's checksum: `shasum -a 256 <file>` (macOS), `sha256sum <file>` (Linux),
`Get-FileHash <file>` (Windows).

## From a file in the admin console

1. Put the `.gguf` file under `backends.models_dir`.
2. Sign in as an admin ([Create the first admin](../first-admin/)) and open **Models** →
   **On this server**.
3. Choose **Add a model**, fill in the name, the file path (relative to the models folder),
   capabilities, context size and load mode, and save.
4. Use **Load** to start it now, or let it load on the first request.

## From Hugging Face

The catalog searches Hugging Face for GGUF repositories, downloads one variant, checks its size
and SHA-256 against Hugging Face's listing, and registers it. It is off by default because it
makes outbound requests.

1. Turn it on (no restart needed):

   ```bash
   manthan-server --config <config> flags set models.catalog.enabled true
   ```

   or open **Settings** → **Feature flags** in the admin console and override
   `models.catalog.enabled`. While it is off, the **Catalog** tab says so and links to the flag.

2. In the admin console, open **Models** → **Catalog**. **Picked for this server** lists
   curated models; **Hugging Face** searches, or **Install from a link** opens one repository.
   Each file shows its quantisation, size, memory estimate and whether it fits
   `models.memory_budget_mb`. Name the model, read and accept its licence, and choose
   **Download and install**. The download shows at the top of the Catalog tab with its
   progress and steps, and can be cancelled; the model shows on **On this server** once it is
   done.

   Or from the command line (the command waits until the download finishes):

   ```bash title="macOS and Linux"
   manthan-server --config <config> models curated            # a short list of suggestions
   manthan-server --config <config> models search "<words>"
   manthan-server --config <config> models files <owner>/<repo>
   manthan-server --config <config> models install <owner>/<repo> <file.gguf> \
       --name my-model --accept-license
   ```

   ```powershell title="Windows (PowerShell)"
   manthan-server --config <config> models curated            # a short list of suggestions
   manthan-server --config <config> models search "<words>"
   manthan-server --config <config> models files <owner>/<repo>
   manthan-server --config <config> models install <owner>/<repo> <file.gguf> `
       --name my-model --accept-license
   ```

   `install` takes every file of a split model, plus `--revision`, `--mmproj`,
   `--display-name`, `--capabilities`, `--ctx-size`, `--parallel` and `--max-output-tokens`.
   `models downloads` lists the jobs. A model installed from the command line is seen by a
   running server after a restart.

Downloads land under `hf/<owner>/<repo>/` in the models folder. For gated repositories, give a
Hugging Face token through `MANTHAN_CATALOG__HF__TOKEN` (or `..._TOKEN_FILE`). Limits: the flags
`models.catalog.max_download_bytes` (default 20 GiB) and `models.catalog.min_free_disk_mb`
(default 5120 MB of free space must remain).

## From Ollama

Manthan can copy a model out of your local Ollama store. It reads the store only; it never runs
Ollama or contacts Ollama's registry.

1. Turn it on:

   ```bash
   manthan-server --config <config> flags set models.ollama.import_enabled true
   ```

2. In the admin console, open **Models** → **Catalog** and use the **Ollama** section, or:

   ```bash
   manthan-server --config <config> models ollama-list
   manthan-server --config <config> models import-ollama <name>:<tag> --name my-model --accept-license
   ```

The store is found at `catalog.ollama.dir`, else `$OLLAMA_MODELS`, else `.ollama/models` in your
home folder. Models that Ollama runs with its own engine may use an architecture this
`llama-server` build does not know; the list shows the architecture, and loading reports it if so.

## Check that it works

```bash
manthan-server --config <config> doctor --offline
```

The `models`, `checksums` and `memory` checks look at every model. Then send a request: see
[Make your first API key](../first-api-key/) and [Connect](../../connect/).

More on load modes, memory and aliases: [Models](../../admin/models/).
