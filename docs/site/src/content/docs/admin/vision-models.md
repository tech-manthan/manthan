---
title: Set up a vision model
description: Register a GGUF model with its vision projector so chat can take images, and decide whether the server may fetch image links.
sidebar:
  order: 23
---

By the end of this page a model on your server answers questions about pictures sent in chat
(see [Images in chat](../../connect/images/)).

## 1. Get a vision model and its projector

A vision model in GGUF comes as two files: the model and a projector (`mmproj-*.gguf`) that turns
images into tokens. Both must come from the same model release. On a 16 GB machine a 4B model
in `Q4_K_M` with an F16 projector fits well (about 3.5 GB together), for example Qwen3.5-4B
from the Hugging Face repository `unsloth/Qwen3.5-4B-GGUF` (Apache-2.0):
`Qwen3.5-4B-Q4_K_M.gguf` and `mmproj-F16.gguf`.

With the admin console's **Models** → **Catalog**, pick the model file and its projector;
`manthan-server models install` takes the projector with `--mmproj <file>`. Or download both into
your models folder yourself.

## 2. Register it

```toml
[[models]]
name = "my-vision-model"                 # example name
backend = "llama_server"
capabilities = ["chat", "vision"]        # add "tools" if the model does tool calls
path = "unsloth__Qwen3.5-4B-GGUF__Qwen3.5-4B-Q4_K_M.gguf"
mmproj_path = "unsloth__Qwen3.5-4B-GGUF__mmproj-F16.gguf"
ctx_size = 8192
parallel = 1
```

`vision` needs `mmproj_path`; Manthan passes it to `llama-server` as `--mmproj`. Images also
need the flag `features.vision`, which is on by default. `limits.max_images` (default 4 per
request) and `limits.max_image_bytes` (default 5 MiB each) cap what a request may carry.

## 3. Image links (optional)

By default images must be sent as data URLs, so the server never downloads anything for a
client. To accept `http(s)` links too, turn on:

```bash
manthan-server --config <config> flags set features.vision_remote_urls true
```

The server then fetches each linked image once, with these protections: it resolves the host and
refuses loopback, private, link-local and other non-public addresses; it connects only to the
address it checked; it uses no proxy and sends no cookies; it checks every redirect the same
way; and it checks the type, size and first bytes of the answer. Settings in `[images]`
([settings](../../reference/settings/)):

| Key | Default | What it does |
|---|---|---|
| `fetch_allowed_networks` | `[]` | private networks the server may still fetch from, for example `["192.168.1.0/24"]` for an image host on your own network |
| `fetch_timeout` | `"10s"` | time for one image, redirects included |
| `fetch_max_redirects` | `3` | redirects followed |

Only allow networks you trust: anyone who may chat can make the server fetch from them.

## 4. Check it

Restart the server, then send a picture as in [Images in chat](../../connect/images/). A model
without `vision` answers "This model does not take images."; a missing projector shows as a
load error in **Models** → **On this server**.
