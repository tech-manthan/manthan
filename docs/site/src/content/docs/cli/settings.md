---
title: Settings files
description: The manthan CLI's config.toml, the three settings.json layers and its environment variables.
sidebar:
  order: 7
---

:::note[Coming in a later release]
The file formats below are defined and parsed by the engine; the CLI that reads them arrives
in a later release. Keys may still change until then.
:::

The CLI has two kinds of files, both under `~/.manthan` (or `MANTHAN_CLI_HOME`).

## config.toml: provider, model and behaviour

`~/.manthan/config.toml`. Later wins: built-in defaults → this file → `MANTHAN_CLI_*`
environment variables → command-line options. Unknown keys are errors.

```toml
model = { provider = "manthan", model = "<model name>" }    # no default

[server]
url = "https://your-server.example"
flags_refresh_secs = 300

[providers.manthan]
kind = "manthan-server"
base_url = "https://your-server.example/v1"

[context]
compact_percent = 85           # summarise older turns above this share of the context
micro_compact_percent = 60
reserve_output_tokens = 4096
max_import_depth = 5

[tools]
bash_timeout_secs = 120
bash_max_timeout_secs = 600
max_output_bytes = 30000       # longer tool output is saved to a file, the model sees head and tail
web_fetch_max_bytes = 5242880

[ui]
show_reasoning = true
color = true                   # NO_COLOR also turns colour off
```

## settings.json: permissions per user and project

Three layers, merged in this order:

| File | Scope | Commit it? |
|---|---|---|
| `~/.manthan/settings.json` | you, every project | — |
| `<project>/.manthan/settings.json` | the project, shared | yes |
| `<project>/.manthan/settings.local.json` | you, this project | no (keep it git-ignored) |

Single values: the later layer wins. Rule lists: merged from all layers, then this session's
approvals, then `--allow` / `--deny`. Unknown keys are errors.

```json
{
  "permissions": {
    "allow": ["Bash(npm test:*)", "Edit(src/**)"],
    "ask": ["Bash(git push:*)"],
    "deny": ["Read(./.env)"],
    "defaultMode": "default",
    "additionalDirectories": ["../shared-lib"]
  },
  "model": "manthan/<model name>",
  "env": { "CARGO_TERM_COLOR": "never" }
}
```

`defaultMode` is one of `plan`, `default`, `accept-edits`, `bypass` ([Modes](../modes/)).
Rule syntax: [Permissions and rules](../permissions/).

## Environment variables

| Variable | Effect |
|---|---|
| `MANTHAN_CLI_HOME` | the CLI's folder (default `~/.manthan`) |
| `MANTHAN_CLI_ALLOW_BYPASS=1` | permits `bypass` mode |
| `MANTHAN_CLI_*` | any `config.toml` key, for example `MANTHAN_CLI_MODEL` |
| the names in `api_key_env` | provider API keys |
| `NO_COLOR` | no colour |
