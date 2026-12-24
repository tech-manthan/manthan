---
title: Sign in and choose a provider
description: Connect the manthan CLI to Manthan Server with device login, or to another model provider.
sidebar:
  order: 3
---

:::note[Coming in a later release]
`manthan login`, `logout`, `status` and the config file below are not in the `manthan` binary on
`main` yet. This page describes the design.
:::

## Sign in to Manthan Server

```bash
manthan login https://your-server.example    # your server's public_url
```

The CLI starts a device login: it shows a code and opens `{public_url}/ui/device`, where you
sign in and approve the code. Its tokens are stored in `~/.manthan/credentials.json`
(owner-only, one entry per server, never printed or logged). `manthan status` shows the
connection; `manthan logout` removes it. At sign-in, and every `server.flags_refresh_secs`
seconds, it reads the server's client-visible flags.

The server side is already available: see [The manthan CLI](../../connect/manthan-cli/) under
Connect.

## Choose a model and provider

`~/.manthan/config.toml` names the model and the providers. Nothing has a built-in address or
model: you set them.

```toml
model = { provider = "manthan", model = "<model name from your server>" }

[server]
url = "https://your-server.example"          # written by manthan login

[providers.manthan]
kind = "manthan-server"
base_url = "https://your-server.example/v1"
```

Other provider kinds are `anthropic`, `openai` and `openai-compatible` (any OpenAI-compatible
endpoint); each takes a
`base_url` and `api_key_env`, the name of the environment variable holding its key. Settings can
also come from `MANTHAN_CLI_*` environment variables (for example `MANTHAN_CLI_MODEL`) and
command-line options, which win over the file. See [Settings files](../settings/).
