---
title: Sign in and choose a provider
description: Connect the manthan CLI to Manthan Server with device login, or to another model provider.
sidebar:
  order: 3
---

## Sign in to Manthan Server

```bash
manthan login https://your-server.example    # your server's public_url
```

The CLI starts a device login: it prints a code and the address of the server's device page
(`{public_url}/ui/device`). Open it in a browser, sign in and approve the code; only approve a
code from a login you started yourself. Its tokens are stored in `~/.manthan/credentials.json`
(owner-only, one entry per server, never printed or logged). `manthan status` shows the
connection; `manthan logout` removes it. At sign-in, and every `server.flags_refresh_secs`
seconds, it reads the server's client-visible flags.

To pick the model at the same time, pass it as `<provider>/<model>`, the form every `--model`
takes (a bare model name works too):

```bash
manthan login https://your-server.example --model manthan/<model name>
```

This writes `model = { provider = "manthan", model = "<model name>" }`. Without `--model`, the
CLI keeps the model you have, or offers the server's models to choose from. If a prompt fails
with "unknown model", the message names the provider and lists the models the server offers.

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

To use a Manthan Server API key instead of the device login, add
`api_key_env = "<VARIABLE>"` to `[providers.manthan]` and put the key in that environment
variable; the key itself never goes in the file.

When the server rejects the login (an expired or revoked sign-in), the error ends with what to
do: `authentication failed: …; run \`manthan login\` to sign in again`. With an API key it names
the variable to check (`check the API key in <VARIABLE>`); a provider without a key that asks
for one says to set `api_key_env`. `manthan exec` exits with `2` for these, as for a missing
login.

Other provider kinds are `anthropic`, `openai` and `openai-compatible` (any OpenAI-compatible
endpoint); each takes a
`base_url` and `api_key_env`, the name of the environment variable holding its key. Settings can
also come from `MANTHAN_CLI_*` environment variables (for example `MANTHAN_CLI_MODEL`) and
command-line options, which win over the file. See [Settings files](../settings/).

An OpenAI-compatible provider reads thinking that a server leaves in the answer between
`<think>` and `</think>` (vLLM without a reasoning parser, for example) as reasoning, so it is
shown folded like any other thinking. Set `think_tags = false` under the
provider to keep such text as it is.
