---
title: Feature flags
description: Change Manthan Server settings while it runs, and target them at roles, plans, users or a percentage of users.
sidebar:
  order: 11
---

This page shows how to read and change feature flags. Flags hold every setting an admin may
change at runtime: sign-up mode, limits, features, model settings, maintenance mode. Boot-time
settings (addresses, paths, secrets) are config instead; see
[Configuration](../../getting-started/configuration/).

The full list of flags, with types and defaults, is the generated settings reference
([Reference](../../reference/)).

## Where a value comes from

Later layers win:

1. **default**, built in;
2. **file**: the `[flags]` part of `manthan.toml`, reloaded when the file changes (no restart);
3. **env**: `MANTHAN_FLAG_<KEY>` with dots as `__`, for example
   `MANTHAN_FLAG_AUTH__SIGNUP__MODE=open`, read at start;
4. **override**: set in the console, the API or `manthan-server flags set`;
5. **rule**: the first matching rule for the person making the request.

Values of the wrong type and unknown keys are refused. A few flags are marked "restart
required" (for example `features.admin_ui`); an override of those is stored and the console shows
"pending restart" until the next start.

## In the console

**Settings** → **Feature flags** lists every flag with its value and where it comes from.
Search by name or description, filter by type, or tick **Only changed** to see the flags set in
the config file or here. Open one to see the value in effect, the config and default values,
**Apply override** (with an optional note for the history) or **Remove the override**, add,
turn off or delete rules for roles, plans, named people or a share of people (**Add rule**;
leave the priority empty for the default), check **What one person gets**, and read its
history.

The other Settings pages (General, Sign-in methods, Email) and **People** → **Invites** and
**Plans** show the flags that matter there as plain controls. Each one says where its value
comes from, has **Use the config value** when it is overridden, and links to the flag's page.

## From the command line

```bash
manthan-server --config <config> flags list --prefix auth.
manthan-server --config <config> flags get auth.signup.mode
manthan-server --config <config> flags set ops.maintenance.enabled true --note "upgrading"
manthan-server --config <config> flags clear ops.maintenance.enabled
manthan-server --config <config> flags explain features.vision --user person@example.test
```

`set` takes a JSON value (`true`, `5`, `'["a","b"]'`); anything that is not JSON is taken as a
string. A running server picks up changes made from another process within a few seconds.

## In the config file

```toml
[flags.auth.signup]
mode = "invite_only"

[flags.features]
vision = true

[[flags.rules]]
flag = "limits.max_output_tokens"
match = { roles = ["admin"] }
value = 32768
priority = 10          # optional, default 100; lower is checked first
```

## Rules

A rule gives a flag another value for some people. `match` may hold `users` (`usr_...` ids),
`roles` (`admin`, `member`), `plans` (plan names) and `percent` (0–10000, in hundredths of a
percent, for gradual rollouts); every field given must match. Each flag says which of these it
accepts; flags such as `auth.signup.mode` act before anyone is signed in and take no rules.
Rules from the file cannot be edited in the console.

## Useful flags

| Flag | Default | Use |
|---|---|---|
| `ops.maintenance.enabled` | `false` | answer model, sign-up and sign-in requests with `503 maintenance`; admin keeps working |
| `ops.maintenance.message` | "Manthan is down for maintenance." | the message shown |
| `ops.log_level` | `info` | log filter, applied live |
| `auth.signup.mode` | `invite_only` | who can join |
| `features.logprobs` | `false` | allow `logprobs` |
| `api.openapi.public` | `false` | serve `/openapi.json` without sign-in |
| `models.catalog.enabled` | `false` | the Hugging Face model catalog |
| `models.ollama.import_enabled` | `false` | Ollama import |

Clients can read the flags marked client-visible at `GET /v1/flags`.

## Policy for the coding agent

The `agent.*` flags set policy for everyone's `manthan` agent. The agent reads them from
`GET /v1/flags` at sign-in and every `server.flags_refresh_secs`, and they only tighten what
people's own settings allow (the vision model and the org memory supply defaults). Choose them
per plan, role or person with rules.

| Flag | Default | Use |
|---|---|---|
| `agent.default_permission_mode` | `unset` | the mode sessions start in (`--mode` still wins); `unset`: people's settings decide |
| `agent.bypass_mode_allowed` | `true` | `false`: bypass mode is refused |
| `agent.auto_mode_allowed` | `true` | `false`: auto mode is refused |
| `agent.compaction.threshold` | `0` | percent of the context at which sessions compact; `0`: people's own setting |
| `agent.sandbox.required` | `false` | refuse shell commands without the OS sandbox |
| `agent.sandbox.network_allowlist` | `[]` | hosts sandboxed commands may reach |
| `agent.mcp.allowed_servers` | `[]` | MCP server names people may add; empty: no limit |
| `agent.mcp.denied_servers` | `[]` | MCP server names never started |
| `agent.hooks.managed_only` | `false` | only managed and server-policy hooks run |
| `agent.plugins.allowed_marketplaces` | `[]` | plugin marketplaces allowed; empty: no limit |
| `agent.subagents.max_parallel` | `4` | most subagents at once per session |
| `agent.media.vision_model` | `""` | default model that describes images |
| `agent.memory.org_memory` | `""` | text added to every session's memory |
| `agent.policy` | `{}` | a whole settings file for the agent (see below) |

`agent.policy` holds a settings file as JSON (at most 64 KiB), the same format as
`~/.manthan/settings.json`: deny and ask rules, sandbox settings, hooks, MCP server lists,
`allowManagedPermissionRulesOnly` and `allowManagedHooksOnly`. It is not in `GET /v1/flags`;
each signed-in agent fetches it from `GET /v1/agent/policy` and puts it above people's own files.
An agent refuses a policy that is not a valid settings file and keeps the last good one, so try a
new policy on yourself first with a `users` rule:

```sh
manthan-server flags set agent.policy '{"permissions": {"deny": ["Bash(curl:*)"]}}'
```

Details: [Permissions and rules](../../cli/permissions/#policy-from-the-server).
