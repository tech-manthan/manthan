---
title: Configuration
description: How manthan.toml, environment variables and command-line options combine, where secrets go, and how to see the merged result.
sidebar:
  order: 5
---

This page explains how Manthan Server reads its settings, so you know where to change something
and why a value is what it is. Every key is listed in the settings reference (generated; see
[Reference](../../reference/)).

## Two kinds of settings

- **Config** (`manthan.toml`): what the server needs at boot, such as the listen address, the
  database, paths, the public URL and the mail transport. A change needs a restart.
- **Feature flags**: everything an admin may change while the server runs, such as the sign-up
  mode, limits and features. They can be set in the `[flags]` part of the same file, by
  environment variables, from the admin console or with `manthan-server flags`, and most take
  effect without a restart. See [Feature flags](../../admin/feature-flags/).

A setting is always one or the other, never both.

## Where the file is

The server reads the file given by `--config <path>`, else the one named by the environment
variable `MANTHAN_CONFIG`, else `./manthan.toml`. A missing file is fine (all defaults); a file
that cannot be read or does not parse stops the server.

`--config` works before or after any subcommand:
`manthan-server --config <config> serve` and `manthan-server serve --config <config>` are the
same.

## Layers

Later layers win:

1. built-in defaults,
2. `manthan.toml`,
3. environment variables `MANTHAN_<SECTION>__<KEY>`: the key path in upper case with `__`
   between levels, for example `exposure.public_url` → `MANTHAN_EXPOSURE__PUBLIC_URL`. Lists use
   TOML syntax: `MANTHAN_EXPOSURE__EXTRA_ORIGINS='["https://app.example"]'`. Models
   (`[[models]]`) cannot be set this way.
4. command-line options of `serve` (`--bind`, `--public-url`, `--database-url`, `--log-format`).

**Unknown keys are rejected**, with the key and where it came from (file and line, or the
variable name). All errors are reported at once.

## See the merged result

```bash
manthan-server --config <config> config show
```

prints one line per setting with its value and where it came from, for example
`server.bind = "127.0.0.1:8080"  # default` or `... # manthan.toml:3`. Secrets are shown as
`"<redacted>"`.

## Secrets

Secrets never go in `manthan.toml`. If the file contains one, the server refuses to start with
"secret `<key>` must come from env or a file". Give each secret through its environment variable
or a file:

| Secret | Environment variable | File |
|---|---|---|
| Database URL with a password | `MANTHAN_DATABASE__URL` | `MANTHAN_DATABASE__URL_FILE` |
| SMTP password | `MANTHAN_EMAIL__SMTP__PASSWORD` | `MANTHAN_EMAIL__SMTP__PASSWORD_FILE` |
| Turnstile (CAPTCHA) secret | `MANTHAN_AUTH__TURNSTILE__SECRET` | `MANTHAN_AUTH__TURNSTILE__SECRET_FILE` |
| Hugging Face token | `MANTHAN_CATALOG__HF__TOKEN` | `MANTHAN_CATALOG__HF__TOKEN_FILE` |
| Metrics bearer token | `MANTHAN_TELEMETRY__METRICS__TOKEN` | `MANTHAN_TELEMETRY__METRICS__TOKEN_FILE` |
| Proxy shared secret | — | `server.proxy_secret_file` |
| JWT signing key | — | `auth.jwt.key_file` (generated in the data folder if unset) |
| Upstream key of an `openai_compat` model | the variable named by that model's `api_key_env` | — |

A trailing newline in a secret file is ignored.

## Files the server writes

Everything the server writes goes into `data.dir` (default `data`): the SQLite database, the
generated JWT signing key, `mail.log` and the `llama-server` logs. The folder is created
owner-only (mode 0700) and its files 0600; on Windows the server sets an equivalent protected
ACL. `doctor` checks these permissions.

## Every URL comes from `public_url`

`exposure.public_url` is the one place the server's external address is set. Links in emails,
invite links, the device-login page, the allowed browser origins and the token issuer are all
built from it. Requests whose `Host` is not the host of `public_url`, a loopback name, or a host
in `exposure.extra_origins` are refused with `421 misdirected_request`; `server.internal_hosts`
adds names that only probes and workers inside your network use (a pod or Service name). See
[Go public](../go-public/).
