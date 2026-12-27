---
title: Troubleshooting
description: Find out what is wrong with doctor, and fix the most common Manthan Server problems.
---

Start here when something does not work. Most problems show up in `doctor`, and every error the
API returns has a stable `code` you can look up below.

## Check the setup with doctor

```bash
manthan-server --config <config> doctor
```

`doctor` only reads: it opens the database read-only and starts, stops or changes nothing. The one
exception is the `bucket` check, which writes, reads back and deletes one small probe object. Run
it from the same folder as the server (relative paths in the config resolve against it). Each
line is `[ok  ]`, `[warn]`, `[FAIL]` or `[skip]`, with a `(fix: ...)` hint. The exit code is not
zero when a check fails.

| Check | Looks at |
|---|---|
| `config` | the file loads and is not writable by others, flags are valid, settings that clash (a tunnel without `public_url`, the log mailer with a tunnel), where the client IP comes from |
| `files` | the user running it, owner and permissions of the data folder, database, JWT key and `mail.log` |
| `database` | reachable, migrations current |
| `llama-server` | the binary is found, and its version |
| `models` | every model file is inside `backends.models_dir` |
| `checksums` | every file with a `sha256` matches it (slow for big models) |
| `memory` | always-loaded models plus each on-demand model fit `models.memory_budget_mb`, leaving a quarter of RAM free |
| `disk` | free space for models and data |
| `listener` | `server.bind` is free, or a Manthan server answers on it |
| `cluster` | in cluster mode: Postgres, Valkey and a shared JWT key are set; warns about a local files folder or no sealing key ([Run several servers](../admin/several-servers/)) |
| `workers` | warns when `cluster.workers.allowed_base_urls` holds an `http://` URL whose host is not on this machine, a private network or the tailnet (`100.64.0.0/10`, `*.ts.net`): prompts and the engine key would cross the internet unencrypted ([GPU workers](../admin/workers/)) |
| `valkey` | in cluster mode: Valkey answers, which replicas run, and that they share the JWT signing key, the sealing key and the version |
| `bucket` | with `files.store = "s3"`: the bucket takes a write, a read and a delete ([Upload storage](../admin/file-storage/)) |
| `exposure` | the tunnel's state (Tailscale Funnel or Cloudflare) |
| `public-url` | `public_url` resolves, its TLS certificate is valid, `/healthz` answers through it |
| `sse` | one short streaming chat completion through `public_url` finishes |

Options: `--offline` skips `public-url`, `sse`, `valkey` and `bucket`; `--skip <check>` (repeatable); `--json`;
`--timeout <secs>` (each probe, default 10); `--sse-timeout <secs>` (default 120, a model may
have to load); `--model <name>` for the `sse` check. The `sse` check needs an API key, read from
the variable `MANTHAN_DOCTOR_API_KEY`, another variable named with `--api-key-env`, or the first
line of `--api-key-file <path>`. It never takes a key as an argument and never prints it.

Also useful: `manthan-server --config <config> config show` (every setting and where it came
from), `GET /healthz` (the process is up) and `GET /readyz` (ready to serve: database answers,
`always` models are ready, at least one model is enabled).

## Where the logs are

| OS | Server log |
|---|---|
| macOS (service) | `~/Library/Logs/manthan/manthan-server.err.log` and `.out.log` |
| Linux (service) | `journalctl -u manthan-server -f` |
| Windows (service) | `%ProgramData%\Manthan\logs\manthan-server.log` |
| In a terminal | standard error |

Each model's `llama-server` log is in `sidecars/<model>.log` in the data folder. Raise the log
level live with `manthan-server --config <config> flags set ops.log_level debug` (and
`flags clear ops.log_level` afterwards). Logs never contain secrets, and contain no prompts
unless `privacy.log_prompts` is on.

## The server does not start

| Message or symptom | Fix |
|---|---|
| an unknown key, with file and line | remove or correct the key; `config show` lists the valid ones |
| "secret `<key>` must come from env or a file" | move the value to its environment variable or `*_file` ([Configuration](../getting-started/configuration/#secrets)) |
| pending migrations | run `manthan-server --config <config> migrate`, or set `database.auto_migrate = true` |
| refuses a TCP bind with a tunnel provider | use `server.bind = "unix:..."` (macOS, Linux), or set `server.proxy_secret_file` or `server.trust_loopback_proxy` ([Go public](../getting-started/go-public/)) |
| refuses an `http` `public_url` | use `https`; `http` is allowed only for a loopback host |
| refuses an empty `public_url` | a Unix socket or non-loopback bind needs `public_url` set |
| address in use | another program uses `server.bind`; the `listener` check names it |
| `unix:` bind refused on Windows | Windows has no Unix sockets; use `127.0.0.1:<port>` |

## The web console shows only "Manthan"

The console was not built into this binary. Build it (`just web`, or `npm ci --ignore-scripts &&
npm run build` in `web/admin`), rebuild `manthan-server`, and restart. If the console is gone
entirely, check the flag `features.admin_ui` (it needs a restart).

## A model does not load

- **`503 model_unavailable`**: the model does not fit `models.memory_budget_mb` next to the
  ones loaded, and none can be evicted yet (`models.min_resident`). Unload one, lower
  `ctx_size` or `parallel`, raise the budget if the machine really has the memory, or retry after
  `Retry-After`.
- **State `error` on the Models page**: read `sidecars/<model>.log` in the data folder. Common
  causes: an architecture this `llama-server` build does not know (update llama.cpp), a file that
  is not GGUF, or a wrong checksum (`doctor` checks it).
- **Slow first answer**: an `on_demand` model loads on the first request. Set `load_mode` to
  `always` for the main model.
- **`invalid_model_path`**: the path must be relative to `backends.models_dir` and stay inside it.

## Clients get errors

| Code | Meaning and fix |
|---|---|
| `401 missing_credentials` | no `Authorization: Bearer ...` header |
| `401 invalid_api_key` | the key is wrong, revoked or expired, or `auth.api_keys.enabled` is off |
| `403 email_not_verified` | the account's email is not verified: use the link in the mail (`mail.log` with the log mailer), or an admin marks it verified |
| `403 insufficient_scope` | the key lacks the scope (`inference`, `flags:read`, `me:read`) |
| `403 api_key_not_allowed` | API keys do not work on `/admin/*` or for making keys and invites; sign in instead |
| `403 model_not_allowed` | the plan may not use this model ([Models](../admin/models/#who-may-use-a-model)) |
| `403 feature_disabled` | a flag turns this off; `param` names the flag |
| `404 model_not_found` | wrong name, or the model is disabled; check `GET /v1/models` |
| `400 context_length_exceeded` | prompt plus `max_tokens` is over the model's or plan's context |
| `400 max_tokens_too_large` | `max_tokens` is over the plan's `max_output_tokens` or `limits.max_output_tokens` |
| `413 request_too_large` | the body is over `limits.max_request_bytes` |
| `415 unsupported_media_type` | add `Content-Type: application/json` |
| `421 misdirected_request` | the request's host is not the host of `public_url` or a loopback address; use the address from `public_url`, add the origin to `exposure.extra_origins`, or (for probes and workers inside a cluster that call a pod or Service name) add that name to `server.internal_hosts` |
| `429 rate_limit_exceeded`, `tokens_per_day_exceeded`, `concurrency_limit_exceeded` | plan limits; wait for `retry-after` or move to a bigger plan ([Plans](../admin/plans-and-quotas/)) |
| `429 queue_full`, `504 queue_timeout` | the model is busy; retry, or raise `parallel`, `ops.queue.max_depth` or `ops.queue.max_wait` |
| `503 maintenance` | maintenance mode is on (`ops.maintenance.enabled`) |
| `5xx` with a request id | look up the `req_...` id in the server log |

Every response carries `x-request-id`; give it to your admin when you report a problem.

## Sign-in problems

- **"Invalid email or password."** for a correct password: the account may be disabled.
  Right after sign-up it means the address is not confirmed yet: open the link in the "Confirm
  your email address" mail first. Lost it? Use **Forgot password**: a reset also confirms the
  address.
- **Sign-up said "Check your email" but no confirmation link came**: if the address already has
  an account, the mail says "Someone tried to sign up with this address" instead; sign in or reset
  the password. At most 3 of these go to one address per day. See
  [Invites and sign-up](../admin/invites-and-signup/#sign-up-does-not-reveal-existing-accounts).
- **`429 too_many_attempts`**: too many failures; wait for `Retry-After`
  ([Sign-in and security](../admin/sign-in/#throttling)).
- **No mail arrived**: with `email.mailer = "log"` nothing is sent; look in `mail.log` in the
  data folder. With SMTP, check the server log and the [Email](../admin/email/) settings.
- **Links in mails point to the wrong address**: set `exposure.public_url` and restart.
- **Locked out of every admin account**: on the server machine, run
  `manthan-server --config <config> admin create-user --email <address> --admin`.

## Going public does not work

- The `exposure` and `public-url` checks in `doctor` say what is missing.
- Tailscale: MagicDNS, HTTPS certificates and Funnel must be enabled for the machine in the
  tailnet admin console.
- After changing `[exposure]`, restart the server.
- Streams stall behind a proxy: the `sse` check sends a streaming request through
  `public_url` and shows whether it reaches the end.
