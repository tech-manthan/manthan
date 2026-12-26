---
title: Valkey
description: Set up Valkey for several Manthan Server replicas, with a password, a restricted user and TLS.
sidebar:
  order: 25
---

Several replicas share their rate limits, concurrent-stream counts, login throttles, sign-outs,
revoked keys, flag changes and chat "stop" requests through [Valkey](https://valkey.io), the open-source fork of Redis. One server does not
need it. Redis 7 works the same way.

Manthan keeps nothing in Valkey that it cannot rebuild: every key expires on its own, and the
database stays the source of truth. So Valkey needs no backups and no persistence, and losing it
only resets the current rate-limit windows.

## Step 1: install

| System | Command |
|---|---|
| macOS (Homebrew) | `brew install valkey`, then `brew services start valkey` |
| Debian 13, Ubuntu 24.10 and newer | `sudo apt install valkey-server` |
| Fedora, RHEL 9 (EPEL) | `sudo dnf install valkey`, then `sudo systemctl enable --now valkey` |
| Docker | `docker run -d --name valkey -p 6379:6379 valkey/valkey:8` |
| Managed | AWS ElastiCache for Valkey, Google Memorystore for Valkey, Aiven for Valkey, or any Redis 7 service |

## Step 2: configure it

In `valkey.conf` (`/etc/valkey/valkey.conf` on Linux, `$(brew --prefix)/etc/valkey.conf` on
macOS):

```text
# Listen only where the replicas can reach it, never on a public address.
bind 127.0.0.1 10.0.0.5
protected-mode yes

# Nothing to persist: every Manthan key expires on its own.
save ""
appendonly no

# Every Manthan key has an expiry, so evicting the ones closest to it is safe.
maxmemory 256mb
maxmemory-policy volatile-lru
```

256 MB is plenty for thousands of users. Restart Valkey after the change.

## Step 3: a user for Manthan

Give Manthan its own user that can touch only its own keys (`cluster.key_prefix`, default
`manthan:`) and run only the commands it needs:

```bash
valkey-cli ACL SETUSER manthan on '>a-long-random-password' \
  resetkeys '~manthan:*' resetchannels '&manthan:*' \
  -@all +@connection +@read +@write +@pubsub +@scripting +@keyspace -@dangerous +time
valkey-cli ACL SAVE        # with an aclfile; otherwise put the line in valkey.conf as "user ..."
```

Make a long password with `openssl rand -base64 32` (and use only letters and digits, or
percent-encode the others in the URL). Manthan's tests run against exactly this user.

## Step 4: tell Manthan

Put the URL in a file only the server's user can read, and point `cluster.valkey_url_file` at it:

```bash
umask 077
printf '%s\n' 'redis://manthan:a-long-random-password@10.0.0.5:6379/0' > /etc/manthan/valkey-url
```

```toml
[cluster]
mode = "cluster"
valkey_url_file = "/etc/manthan/valkey-url"
```

| URL | Meaning |
|---|---|
| `redis://host:6379` | no password |
| `redis://:password@host:6379` | the `requirepass` password (default user) |
| `redis://user:password@host:6379/2` | an ACL user, database 2 |
| `rediss://user:password@host:6380` | TLS; the server's certificate is checked against the system's trusted roots |

`valkey://` and `valkeys://` mean the same as `redis://` and `rediss://`. The environment variable
`MANTHAN_CLUSTER__VALKEY_URL` works instead of the file. The other keys of `[cluster]` (timeouts,
the key prefix, what happens while Valkey is down) are in the
[settings reference](../../reference/settings/).

Several Manthan installations can share one Valkey if each has its own `cluster.key_prefix` and
its own user.

## TLS

Managed services usually require TLS: use `rediss://`. For your own Valkey, add to `valkey.conf`:

```text
port 0
tls-port 6380
tls-cert-file /etc/valkey/tls/server.crt
tls-key-file  /etc/valkey/tls/server.key
tls-ca-cert-file /etc/valkey/tls/ca.crt
tls-auth-clients no
```

The certificate must be trusted by the replicas' operating system (add your CA to the system
store) and name the host in the URL.

## Check

```bash
valkey-cli --user manthan --pass 'a-long-random-password' PING     # PONG
manthan-server --config /etc/manthan/manthan.toml doctor
```

`doctor`'s **valkey** line says whether Valkey answers and which replicas are running;
`GET /admin/cluster` shows the same with the jobs each replica leads
([Run several servers](../several-servers/#step-5-check)). While
Valkey is down `/readyz` answers 503 `valkey`; see
[When Valkey is down](../several-servers/#when-valkey-is-down).
