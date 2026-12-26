---
title: Incident runbook
description: Step-by-step fixes for the common incidents on a Manthan Server - server down, model crash, disk full, GPU worker down, database locked, tunnel down, leaked key, abusive user.
sidebar:
  order: 29
---

Each section below is one kind of incident: how you notice it, how to confirm it, and what to do,
in order. The commands assume a Mac running the server as a launchd agent (see
[Run as a service](../../getting-started/run-as-service/)); `<config>` is the path of your
`manthan.toml`. Every `manthan-server` command below reads the same config and database as the
running server, and flag changes made from the command line reach a running server within a few
seconds.

## First steps for any incident

1. Look at the outside check and your status page (see
   [Uptime checks](../uptime-and-status/)), and at the firing alerts and dashboards (see
   [Monitoring and alerts](../monitoring/); each alert names the section of this page to read). Post "investigating" on the status page if users are
   affected.
2. Run the read-only check on the server machine:

   ```bash
   manthan-server --config <config> doctor
   manthan-server --config <config> doctor --offline   # skip the public URL and SSE checks
   ```

   Each line is one check (`config`, `files`, `database`, `llama-server`, `models`, `checksums`,
   `memory`, `disk`, `listener`, `cluster`, `valkey`, `bucket`, `exposure`, `public-url`, `sse`,
   `smtp`) with a hint for what to fix. `--json` prints one object for scripts.
3. Read the log: `~/Library/Logs/manthan/manthan-server.err.log` and `.out.log`. Model sidecar
   logs are in `{data.dir}/sidecars/`.
4. If you need time, switch on maintenance mode. Model routes, sign-up and login answer
   "maintenance"; admin pages, health checks and refresh keep working:

   ```bash
   manthan-server --config <config> flags set ops.maintenance.enabled true --note "incident"
   manthan-server --config <config> flags set ops.maintenance.message "Back soon"
   # afterwards
   manthan-server --config <config> flags clear ops.maintenance.enabled
   ```

5. When it is over, write down what happened, when, and what you changed. Admin actions are in
   the audit log (console **Usage and audit**, or `GET /admin/audit`).

## Server down

**You notice:** `/healthz` fails from outside and from the machine (`curl -s
http://127.0.0.1:8080/healthz`, using your `server.bind`).

1. Is it running? `launchctl print gui/$(id -u)/local.manthan.server | head -20`. Look at
   `state` and `last exit code`.
2. Read the end of `~/Library/Logs/manthan/manthan-server.err.log`. Common causes:
   - **Pending migrations** after an upgrade: the server refuses to start. Back up first (see
     [Backups](../backups/)), then `manthan-server --config <config> migrate`.
   - **A config error**: `manthan-server --config <config> config show` prints the merged
     configuration with the source of each value (secrets hidden); fix the value it names.
   - **The port is taken**: `lsof -nP -iTCP -sTCP:LISTEN | grep <port>`.
3. Start it again: `launchctl kickstart -k gui/$(id -u)/local.manthan.server`.
4. Check: `manthan-server --config <config> doctor`.
5. Still down after a restart: run it in the foreground to see the error directly,
   `manthan-server --config <config> serve`, then stop it with Ctrl-C and restart the service.

## A model crashed or will not load

**You notice:** requests for one model fail with `backend_error` or `model_unavailable`;
`manthan_backend_up` is 0; `/readyz` says `models`.

1. The server restarts a crashed sidecar by itself, with a growing pause up to
   `backends.llama_server.restart_backoff_max` (default 60 s). Wait a minute and check the console
   **Models** page or `manthan_backend_restarts_total`.
2. Read the newest file in `{data.dir}/sidecars/` for that model. Common causes: out of memory
   (context too large, or too many models at once), a damaged model file, an updated
   `llama-server` that changed an argument.
3. Check memory and files: `manthan-server --config <config> doctor --offline` (the `memory`,
   `models` and `checksums` lines).
4. Unload and load it again from the console **Models** page (or `POST
   /admin/models/{model_id}/unload`, then `/load`).
5. Out of memory: lower the model's context size or slots, unload other models, or set it to load
   on demand. A damaged file: download it again (console catalogue or `manthan-server models
   install`).
6. While it is down, a fallback chain or alias can send requests to another model (see
   [Routing](../routing/)).

## Disk full

**You notice:** `doctor` shows `disk` failing; `manthan_audit_failures_total` or
`manthan_usage_events_dropped_total` rise; downloads fail; SQLite reports "database or disk is
full".

1. See what is big: `df -h .` and `du -sh <data.dir> <models_dir> ~/Library/Logs/manthan`.
2. Safe to free, in this order:
   - the server logs (`: > ~/Library/Logs/manthan/manthan-server.out.log`, same for `.err.log`;
     they are not rotated);
   - old sidecar logs in `{data.dir}/sidecars/`;
   - unfinished downloads: the console catalogue lists failed jobs;
   - models you no longer serve (delete them in the console, then their files);
   - old local backups (keep the newest one, and one copy off the machine).
3. Never delete the database file or its `-wal` and `-shm` files, the JWT key or `mail.log` while
   the server runs.
4. Lower the retention windows if the database itself is large: `privacy.usage_retention_days`,
   `privacy.audit_retention_days`, `chat.retention`, `files.default_ttl`.
5. Keep room for model downloads: `models.catalog.min_free_disk_mb`.

## GPU worker down

**You notice:** `manthan_worker_up` is 0; the console or `GET /admin/workers` shows the worker as
down; requests for its model are slower (falling back) or fail.

1. A worker that misses its heartbeats for `ops.workers.heartbeat_timeout` is taken out of routing
   by itself. Requests go to the other workers or to the fallback chain.
2. Check the worker machine (for example the RunPod pod): is it running, is the engine (vLLM or
   SGLang) up, does `nvidia-smi` show the GPU? Can it reach the server over the tailnet?
3. Restart the engine and its registration on the worker (see [GPU worker](../gpu-worker/)). It
   registers itself again with its worker token.
4. A worker that will not come back: remove it, `DELETE /admin/workers/{worker_id}`.
5. Rented GPUs cost money while they run: stop pods you are not using.
6. Known problem: `/readyz` reports *not ready* when a model is served only by workers. Do not page
   on `/readyz` alone while that is open.

## Database locked (SQLite)

**You notice:** errors in the log with "database is locked", slow admin pages, sign-in failing.

1. Another program has the database open for writing. Usual suspects: a long `manthan-server
   models install` or `import-ollama` in a terminal, a backup tool copying the file, or an
   `sqlite3` shell left open. Find them: `lsof <data.dir>/manthan.db` (and `-wal`).
2. Close that program (let a download finish or stop it with Ctrl-C).
3. Backups: use the method in [Backups](../backups/) (`sqlite3 ... ".backup"`), never a plain
   copy of the live file.
4. If it happens under normal load, raise `database.sqlite_busy_timeout` (default 5 s) and restart,
   or move to PostgreSQL (see [Several servers](../several-servers/)).

## Tunnel down (Tailscale Funnel)

**You notice:** the outside check fails, but `curl http://127.0.0.1:<port>/healthz` on the machine
works.

1. `tailscale status`: is the Mac connected? If not, `tailscale up`.
2. `tailscale funnel status`: is the funnel still pointing at the server's port?
3. `manthan-server --config <config> doctor` checks the `exposure` and `public-url` lines and
   says what is wrong.
4. Turn it on again with the script from [Go public](../../getting-started/go-public/):
   `scripts/expose-tailscale.sh --config <config>` (dry run), then add
   `--yes-expose-publicly`.
5. The Mac went to sleep: keep it on power with "Prevent automatic sleeping" on (see
   [Run as a service](../../getting-started/run-as-service/)).
6. Check the Tailscale status page for an outage on their side.

## A leaked API key

**You notice:** a key in a public repo, a chat or a log; or usage you do not recognise.

1. Revoke that key at once: console **People** → the person → **Revoke their keys**, or
   `DELETE /admin/api-keys/{key_id}` (the owner can also revoke it on their account page). It
   stops working on the next request.
2. If you cannot tell which key leaked, or many did: switch all API keys off, then back on after
   the owners have made new ones:

   ```bash
   manthan-server --config <config> flags set auth.api_keys.enabled false --note "key leak"
   ```

3. Look at the key's use: console **Usage and audit** filtered by user, or `GET
   /admin/usage/events`.
4. Tell the owner; they create a new key. Ask them to remove the old one from wherever it leaked
   (rewrite git history if it was committed).

Other secrets:

- **A worker token** (`cluster.workers.tokens`): remove it from the config, restart the server,
  then `DELETE /admin/workers/{worker_id}` for any worker that used it; give the real worker a new
  token.
- **The JWT signing key** (`auth.jwt.key_file`): anyone with it can make sign-in tokens. Make a
  new key (`openssl genpkey -algorithm ed25519 -out <data dir>/jwt-<date>.pem`, then
  `chmod 600` it), point `auth.jwt.key_file` at it and do **not** list the old file in
  `auth.jwt.previous_key_files`, then restart. Every access token stops working; then look in the
  audit log for what the key could have been used for.
- **The sealing key** (`secrets.sealing_key`): it protects authenticator secrets and identity
  provider secrets. Put a new key first and keep the old one after it, as in
  [Two-step sign-in](../two-step-sign-in/), restart, then rotate the identity providers' client
  secrets at the providers.
- **SMTP, Hugging Face or Turnstile secrets**: rotate them at the provider and update the secret
  file or environment variable, then restart.

## An abusive user

**You notice:** reports by email, a spike in `manthan_rate_limited_total` or token use from one
account, or content that breaks the Acceptable Use Policy.

1. Find the account: console **Usage and audit** (top users), or `GET /admin/usage`.
2. Stop it now: console **People** → the person → **Disable**. Their sessions are revoked and their
   API keys stop working. (Also possible with `PATCH /admin/users/{user_id}` and
   `{"status":"disabled"}`, or on the server host with
   `manthan-server --config <config> admin disable-user --email <address>`; `admin revoke-keys` and
   `admin sign-out` do the smaller steps.) If reports are on, check **People** → **Reports**, see
   [Abuse reports](../abuse-reports/).
3. Less drastic: move them to a smaller plan (**Plan** on the same page), or revoke only their
   keys.
4. Many new accounts from bots: close or slow sign-up:

   ```bash
   manthan-server --config <config> flags set auth.signup.mode invite_only --note "abuse"
   manthan-server --config <config> flags set auth.signup.per_ip_limit 2
   ```

   and turn on the CAPTCHA (`auth.signup.captcha = "turnstile"` with the Turnstile keys in the
   config; see [Invites and sign-up](../invites-and-signup/)).
5. Keep a record: the audit log keeps the actions; write down why. For illegal content, take advice
   on whether you must report it.
6. Deleting the person's data: `POST /admin/users/{user_id}/anonymise` (cannot be undone; usage
   counts stay).
