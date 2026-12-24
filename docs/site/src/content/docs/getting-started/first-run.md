---
title: Run the server for the first time
description: Write a config file, create the database, check the setup with doctor and start manthan-server.
sidebar:
  order: 4
---

By the end of this page Manthan Server will be running in a terminal on your machine, with its
database created and its setup checked. Running it as a background service comes later
([Run as a service](../run-as-service/)).

The examples write `manthan-server`; use the full path to your binary if it is not on your
`PATH`. `<config>` is the path to your config file.

## 1. Write a config file

Create a folder for the server (for example `~/.config/manthan/` on macOS, `/etc/manthan/` on
Linux, `%ProgramData%\Manthan\` on Windows) and a file `manthan.toml` in it. Make the file
readable only by you (or the service account). Start from this:

```toml
[server]
# Where the server listens. Leave it out to use the default, 127.0.0.1:8080.
# When you go public on macOS or Linux you will switch this to a Unix socket.
# bind = "127.0.0.1:<port>"

[exposure]
provider = "none"     # set when you go public
public_url = ""       # the https URL people use; set when you go public

[database]
url = "sqlite://data/manthan.db?mode=rwc"

[data]
dir = "data"

[email]
mailer = "log"        # mails are written to data/mail.log instead of being sent

[backends]
models_dir = "models"
llama_server.binary = "<full path to llama-server>"

[flags.auth.signup]
mode = "invite_only"
```

Relative paths (`data`, `models`, the socket) are resolved against the directory you start the
server from, so always start it from the same folder.

:::note[Why public_url can stay empty for now]
With an empty `public_url` and a loopback TCP bind, the server uses `http://<server.bind>` as its
own address (and logs a warning). That is enough to try it on this machine. A Unix socket bind
or a public tunnel needs `public_url` set; [Go public](../go-public/) covers that.
:::

See [Configuration](../configuration/) for how the file, environment variables and command-line
options combine.

## 2. Create the database

The server does not change the database on its own. Apply the migrations once now, and again
after every upgrade:

```bash
manthan-server --config <config> migrate
```

(Set `database.auto_migrate = true` if you want `serve` to apply them at start instead.)

## 3. Check the setup

```bash
manthan-server --config <config> doctor --offline
```

`doctor` only reads: it changes, starts and stops nothing. Each line is `[ok  ]`, `[warn]`,
`[FAIL]` or `[skip]`, with a `(fix: ...)` hint when something is wrong. Fix every `[FAIL]` line.
`--offline` skips the checks that go through the public URL; drop it once you have one. See
[Troubleshooting](../../troubleshooting/#check-the-setup-with-doctor) for the full list of checks.

## 4. Start the server

```bash
manthan-server --config <config> serve
```

Stop it with Ctrl-C: it stops taking new requests, gives running streams up to
`server.shutdown_grace` (default 30 s) to finish, and stops the `llama-server` processes it
started.

`serve` also takes `--bind`, `--public-url`, `--database-url` and
`--log-format auto|pretty|json`. Each one overrides the config key of the same name for this run.

## 5. Check that it answers

From the same machine:

```bash title="macOS and Linux"
# with the default bind (use your own address if you set server.bind):
curl http://127.0.0.1:8080/healthz
# with a Unix socket bind, from the server's folder:
curl --unix-socket data/run/manthan.sock http://localhost/healthz
```

```powershell title="Windows (PowerShell)"
# with the default bind (use your own address if you set server.bind):
Invoke-RestMethod http://127.0.0.1:8080/healthz
# Windows has no Unix sockets: bind to 127.0.0.1:<port> instead
```

The answer is `{"status":"ok"}`. `/readyz` tells you whether the server is ready to serve
models; it stays "not ready" until you [add a model](../add-a-model/).

## Next

1. [Add your first model](../add-a-model/).
2. [Create the first admin and sign in](../first-admin/).
