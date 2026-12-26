---
title: Run several servers
description: Run two or more Manthan Server replicas behind one address, on one PostgreSQL database and one Valkey.
sidebar:
  order: 24
---

One Manthan Server is enough for most teams. Run several when one machine is not enough, or
when the service must stay up while a machine restarts. The replicas sit behind one load
balancer and one public address, and share:

| What | Where | Why |
|---|---|---|
| Accounts, keys, usage, flags, uploads' records | one **PostgreSQL** database | every replica sees the same data |
| Rate limits, concurrent streams, login throttles, revocations, flag changes, chat "stop" | one **Valkey** | a limit is one limit, a sign-out or a revoked key is refused on every replica at once, and "stop" on a chat answer works whichever replica receives it |
| Uploaded file bytes | one **S3-compatible bucket** (or one shared folder) | a file uploaded through one replica can be read through another |
| JWT signing key and sealing key | the same files on every replica | a token from one replica is accepted by the others, and secrets sealed on one can be opened on another |
| `manthan.toml` | the same file on every replica (only `server.bind` and `cluster.node_id` may differ) | the same behaviour everywhere |

Background jobs (deleting expired uploads, expired sign-in codes, and usage and audit rows past
their retention) run on **one** replica at a time. The replicas elect it through the database; if
it stops, another takes over within `cluster.leader_lease` (30 seconds by default).

## What you need

- PostgreSQL 14 or newer, reachable from every replica. One database, one user that owns it.
  A server that already runs on SQLite moves its data over with `db copy`: see
  [Move from SQLite to PostgreSQL](../sqlite-to-postgres/).
- Valkey 7 or newer (or Redis 7), reachable from every replica. See [Valkey](../valkey/).
- An S3-compatible bucket for uploads. See [Upload storage](../file-storage/). (A folder that
  every replica mounts at the same path works too, for example NFS, but a bucket is simpler.)
- A load balancer that forwards HTTP to every replica, for example Caddy, nginx, HAProxy or your
  cloud's load balancer.

## Step 1: make the shared keys once

On one machine:

```bash
umask 077
mkdir -p shared
openssl rand -base64 32 > shared/sealing.key
# The JWT signing key: start one server once without auth.jwt.key_file and it writes
# data/jwt-ed25519.pem, or make one with OpenSSL:
openssl genpkey -algorithm ed25519 -out shared/jwt-ed25519.pem
```

Copy both files to every replica (same content, mode 0600, owned by the user the server runs as).
Keep a copy with your backups: without the sealing key, sealed secrets cannot be opened again.

## Step 2: write one config

```toml
[server]
bind = "0.0.0.0:8080"              # or a private address the load balancer reaches

[exposure]
public_url = "https://ai.example.com"   # the load balancer's address, the same on every replica

[database]
url_file = "/etc/manthan/database-url"   # postgres://manthan:<password>@db.internal:5432/manthan
max_connections = 20                     # per replica; keep replicas × this under Postgres max_connections

[auth.jwt]
key_file = "/etc/manthan/jwt-ed25519.pem"

[secrets]
sealing_key_file = "/etc/manthan/sealing.key"

[files]
store = "s3"
[files.s3]
bucket = "manthan-uploads"
region = "eu-central-1"
access_key_id = "<access key id>"
secret_access_key_file = "/etc/manthan/s3-secret"

[cluster]
mode = "cluster"
node_id = "web-1"                         # different on each replica: web-1, web-2, ...
valkey_url_file = "/etc/manthan/valkey-url"   # redis://manthan:<password>@valkey.internal:6379
```

Every key is described in the [settings reference](../../reference/settings/). The server
refuses to start in cluster mode without a `postgres://` database, `cluster.valkey_url` and
`auth.jwt.key_file`.

The pool settings `database.min_connections`, `database.idle_timeout` and `database.max_lifetime`
tune each replica's connections. Behind PgBouncer in transaction mode, set
`database.max_lifetime` below PgBouncer's `server_lifetime`.

## Step 3: migrate once, then start the replicas

Migrations run from one place, before the new version starts anywhere:

```bash
manthan-server --config /etc/manthan/manthan.toml migrate
manthan-server --config /etc/manthan/manthan.toml admin create-user --email you@example.com --admin --password-stdin
```

Then start the service on every replica as on a single server (see the install page for your
OS). Leave `database.auto_migrate` off in cluster mode, so two replicas never migrate at the same
time.

## Step 4: the load balancer

- Send traffic to every replica. Any balancing works (round robin, least connections); no sticky
  sessions are needed.
- **Health check:** `GET /readyz` on each replica. It answers 200 when the database, Valkey and
  the models are ready, and 503 with the failing part (`database`, `valkey`, `models` or
  `shutdown`) otherwise. `GET /healthz` only says the process runs.
- Keep streaming responses flowing: turn response buffering off and set the read timeout to at
  least `limits.request_timeout` (default 10 minutes).
- Do not retry `POST` requests on another replica. A retried `POST /auth/refresh` on another
  replica looks like a stolen token and signs the session out.
- On shutdown a replica answers `/readyz` with 503 first and finishes its streams within
  `server.shutdown_grace`; let the balancer drain it before you stop it.

Caddy, for example:

```text
ai.example.com {
    reverse_proxy web-1.internal:8080 web-2.internal:8080 {
        health_uri /readyz
        health_interval 5s
        flush_interval -1
    }
}
```

## Step 5: check

In the browser or with an admin token, `GET /admin/cluster` on any replica lists the replicas
seen in the last minute, with the background jobs each one leads, and whether Valkey answers:

```bash
curl -s -H "Authorization: Bearer $ADMIN_TOKEN" https://ai.example.com/admin/cluster
```

```json
{
  "object": "cluster", "node_id": "web-1", "mode": "cluster",
  "shared_store": "valkey", "shared_store_ok": true,
  "nodes": [
    {"node_id": "web-1", "version": "…", "last_seen_at": 1798300000, "leads": ["files_sweep", "retention"]},
    {"node_id": "web-2", "version": "…", "last_seen_at": 1798299995, "leads": ["auth_challenges", "chat_retention"]}
  ]
}
```

`node_id` names the replica that answered. A replica refreshes its entry every 10 seconds and
drops out 30 seconds after it stops. On a single server the answer has `mode` `single`, one node
and `shared_store` `memory`.

Then, on any replica:

```bash
manthan-server --config /etc/manthan/manthan.toml doctor
```

In cluster mode `doctor` also runs:

- **cluster**: the settings several replicas need, with a warning for a local files folder or a
  missing sealing key.
- **valkey**: Valkey answers, which replicas are running now, and whether they all use the same
  JWT signing key and sealing key (it compares key ids, never the keys) and the same version.
- **bucket**: writes, reads back and deletes one small object named `manthan-check-…` in the
  bucket.
- **database**: Postgres answers and the migrations are current.

## Upgrades

1. Back up ([Backups](../backups/)).
2. Stop all replicas when the new version has a migration (the release notes say so); otherwise
   you can replace them one at a time.
3. Run `migrate` once with the new binary, then start the replicas with it.
4. `doctor` warns while replicas run different versions.

## When Valkey is down

The database stays the source of truth, so nothing is lost; for the time Valkey is down:

- Inference is refused with 429 and `Retry-After: 1` (`cluster.rate_limit_unavailable = "closed"`,
  the default), or allowed without the shared rate limit (`"open"`). Daily token counts read as 0.
  The shared concurrency counts follow the same setting: `closed` refuses new requests with 429
  `concurrency_limit_exceeded`, `open` lets them through with only each replica's own count.
- "Stop" on a chat answer works only on the replica writing it.
- Sign-outs and revoked keys reach the other replicas within 5 seconds instead of at once; flag
  changes within `cluster.flags_poll_interval` (2 seconds).
- `/readyz` answers 503 `valkey`, so a load balancer that uses it takes all replicas out. If you
  prefer to keep serving, point the health check at `/healthz` instead.

Replicas reconnect on their own when Valkey is back.

## Concurrent streams

A plan's `concurrent_streams` (per user) and `limits.max_concurrent_per_key` (per API key) are
counted in Valkey, so they hold for all replicas together: with a limit of 2, a key gets two
streams in all, not two per replica. Each request holds a slot from admission until it ends
(finished, failed, or the client went away). A slot lasts `cluster.stream_slot_lease` (60 seconds
by default) and is renewed every third of that while the request runs, so a replica that crashes
cannot keep slots: they come back at most one lease later.

## Stopping a chat answer

The replica writing a web chat answer notes it in Valkey. A "stop" that reaches another replica
is passed to the writer, which ends the answer and keeps what was written, as on one server. A new
answer in the same chat, on any replica, also ends one still being written.

## Known limits

- A retried `POST /auth/refresh` gets the same answer only on the replica that answered first
  (see Step 4): load balancers must not retry it on another replica.
- The model catalog downloads to the replica that started the download, into its own
  `backends.models_dir`. Put models on every replica (or on shared storage) yourself.
