---
title: Set up a reranker model
description: Run a GGUF reranker with llama.cpp's reranking mode, or pass rerank through to vLLM, and turn on /v1/rerank.
sidebar:
  order: 21
---

By the end of this page your server answers `POST /v1/rerank` (see [Rerank](../../connect/rerank/))
with a local reranker model. A reranker is small: a 0.6B model in Q8 takes about 0.7 GB of memory.

## 1. Get a reranker model

Any GGUF reranker that `llama-server --reranking` supports works. A good small one, under the
Apache-2.0 licence, is Qwen3-Reranker-0.6B in Q8_0 (about 640 MB). With the repository's
download script:

```bash title="macOS and Linux"
scripts/download-models.sh rerank
```

or from the admin console's **Models** → **Catalog** (search `Qwen3-Reranker`), or download
`qwen3-reranker-0.6b-q8_0.gguf` from the Hugging Face repository `ggml-org/Qwen3-Reranker-0.6B-Q8_0-GGUF`
into your models folder (`backends.models_dir`) yourself.

## 2. Register it

In `manthan.toml`:

```toml
[[models]]
name = "my-reranker"                    # example name
backend = "llama_server"
capabilities = ["rerank"]               # alone: a reranker does nothing else
path = "ggml-org__Qwen3-Reranker-0.6B-Q8_0-GGUF__qwen3-reranker-0.6b-q8_0.gguf"
ctx_size = 4096
parallel = 1
```

Manthan starts this model's `llama-server` with `--reranking`. `rerank` cannot be combined with
other capabilities, and `pooling` may only be `rank` (or left out). Each document is read
together with the query, so one query plus one document must fit in `ctx_size / parallel`.

Or, in the admin console, **Models** → **On this server** → **Add a model** with the capability
`rerank`.

### A remote engine instead

An `openai_compat` model with the `rerank` capability sends the request to `{url}/rerank`.
vLLM serves that route for its cross-encoder and reranker models:

```toml
[[models]]
name = "my-reranker"
backend = "openai_compat"
capabilities = ["rerank"]
url = "http://gpu-box.example:8000/v1"  # example address of your vLLM server
api_key_env = "VLLM_API_KEY"            # optional
```

## 3. Turn the route on

`POST /v1/rerank` is off until the flag `features.rerank` is on:

```bash
manthan-server --config <config> flags set features.rerank true
```

or **Settings** → **Feature flags** in the admin console. Like every `features.*` flag it can be
on for some roles, plans or people only.

## 4. Check it

Restart the server if you edited the config, then:

```bash title="macOS and Linux"
curl "$MANTHAN_BASE_URL/rerank" -H "Authorization: Bearer $MANTHAN_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model":"my-reranker","query":"What do pandas eat?","documents":["Paris is in France.","Pandas eat bamboo."]}'
```

The second document should come first with a score near 1. Requests show in
**Usage** with the endpoint `rerank`.
