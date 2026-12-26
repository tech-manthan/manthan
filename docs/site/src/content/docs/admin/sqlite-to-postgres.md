---
title: Move from SQLite to PostgreSQL
description: Copy a Manthan Server's SQLite database into PostgreSQL with `manthan-server db copy`, switch the config, check it, and roll back if needed.
sidebar:
  order: 13
---

A new server keeps everything in one SQLite file (`data/manthan.db`). That is fine for one
machine. Move to PostgreSQL when you want to [run several servers](../several-servers/), use a
managed database with point-in-time recovery, or keep the database on another machine.

`manthan-server db copy` does the move. It:

- refuses unless the SQLite database has every migration of this version applied, and the
  PostgreSQL database is new and empty (or only migrated, with no rows of its own);
- holds SQLite's write lock for the whole copy, and refuses if another program is writing the
  file;
- applies the migrations to PostgreSQL, then copies every table in one transaction, keeping ids,
  times, JSON, true/false values and empty values exactly;
- compares the row count and a checksum of every row of every table on both sides **before** it
  commits. If anything differs, nothing is committed.

The SQLite file is only read. It stays as it was, which is how you [roll back](#roll-back).

You need about 15 minutes, a short downtime (the copy itself takes seconds for most servers), and
PostgreSQL 14 or newer. These steps use PostgreSQL 16.

## Step 1: install PostgreSQL

### macOS (Homebrew)

```bash
brew install postgresql@16
```

PostgreSQL listens on port 5432 by default. If another PostgreSQL already uses that port (check
with `lsof -nP -iTCP:5432 -sTCP:LISTEN`), give this one its own port **before** starting it, for
example 5433:

```bash
conf="$(brew --prefix)/var/postgresql@16/postgresql.conf"
sed -i '' 's/^#*port = .*/port = 5433/' "$conf"
grep '^port' "$conf"                     # port = 5433
```

Start it as a service (it also starts at login), and check it answers:

```bash
brew services start postgresql@16
"$(brew --prefix postgresql@16)/bin/pg_isready" -h 127.0.0.1 -p 5433
```

Homebrew's PostgreSQL listens only on this machine and makes your macOS user its superuser. Put
its tools on your `PATH` for the next steps:

```bash
export PATH="$(brew --prefix postgresql@16)/bin:$PATH"
```

### Linux (Debian, Ubuntu)

```bash
sudo apt install postgresql              # Ubuntu 24.04 ships 16; Debian 12 ships 15, also fine
sudo systemctl enable --now postgresql
pg_isready -h 127.0.0.1 -p 5432
```

The superuser is the `postgres` system user: run the `psql` and `createdb` commands below as
`sudo -u postgres psql …` and `sudo -u postgres createdb …`. Use port 5432 unless you changed it.

## Step 2: make the user, the password and the database

The password is generated and goes straight into a file only you can read. Hex characters need
no escaping in a URL. Keep the file next to `manthan.toml` (here in a `secrets` folder), owned by
the user the server runs as.

```bash
umask 077
mkdir -p secrets
openssl rand -hex 24 > secrets/postgres-password
PGPORT=5433                               # 5432 on Linux, or the port you chose

psql -h 127.0.0.1 -p "$PGPORT" -d postgres \
  -c "CREATE ROLE manthan LOGIN PASSWORD '$(cat secrets/postgres-password)'"
createdb -h 127.0.0.1 -p "$PGPORT" --owner=manthan manthan

printf 'postgres://manthan:%s@127.0.0.1:%s/manthan\n' \
  "$(cat secrets/postgres-password)" "$PGPORT" > secrets/database-url
chmod 600 secrets/postgres-password secrets/database-url
ls -l secrets                             # both -rw-------
```

On Linux, prefix the `psql` and `createdb` lines with `sudo -u postgres` and drop `-h 127.0.0.1`
from them.

The URL file holds the password, so it is never typed on a command line (other users of the
machine can see command lines) and never stored in `manthan.toml`. If the database is on another
machine, put its host in the URL and add `?sslmode=require` at the end.

## Step 3: try it without writing

A dry run checks both databases and counts what it would copy:

```bash
manthan-server --config manthan.toml db copy --to-file secrets/database-url --dry-run
```

Without `--from`, the source is the database in your config (`database.url`). The output lists
every table with its row count and ends with `dry run: would copy … rows in … tables; nothing was
written`. Fix whatever it refuses before you go on; the messages say what to do.

## Step 4: stop the server and back up

Stop every process that uses the database (the server, and any `manthan-server` command still
running):

| How it runs | Stop |
|---|---|
| macOS, launchd ([run as a service](../../getting-started/run-as-service/)) | `launchctl bootout gui/$(id -u)/local.manthan.server` |
| Linux, systemd | `sudo systemctl stop manthan-server` |
| By hand | Ctrl-C in its terminal |

Then make a backup of the data folder, as in [Backups](../backups/):

```bash
cp -a data "data-before-postgres-$(date +%F)"
```

The copy refuses while another program writes the SQLite file. A server that is running but idle
does not hold the write lock, so stopping it is your job: anything it wrote after the copy would
be missing from PostgreSQL.

## Step 5: copy

```bash
manthan-server --config manthan.toml db copy --to-file secrets/database-url
```

It prints a line per table, with `same` when the count and checksum match, and ends with:

```text
copied 3658 rows in 42 tables; every row count and checksum matches
```

If it stops with an error, nothing was committed: fix the cause and run it again. If it says the
target is not empty after a failed earlier attempt, drop and make the database again
(`dropdb -h 127.0.0.1 -p "$PGPORT" manthan`, then the `createdb` line of step 2).

The options: `--from <url or path>` or `--from-file <file>` for another SQLite file, `--to <url>`
(avoid: the password shows in the process list), and `--batch-rows <n>` (rows per statement,
default 1000).

## Step 6: switch the config

In `manthan.toml`, replace the SQLite URL with the file:

```toml
[database]
# url = "sqlite://data/manthan.db?mode=rwc"     # the old database, kept for rolling back
url_file = "secrets/database-url"
```

`url_file` wins over `url` (and over `MANTHAN_DATABASE__URL`), so check that no environment
variable or service file still sets the old URL. Relative paths are read from the server's
working folder; use an absolute path if the server runs from elsewhere.

Uploaded files (`data/files`), the JWT key and the sealing key stay where they are: the database
only holds their records.

## Step 7: start and check

```bash
manthan-server --config manthan.toml doctor --offline
```

The `database` line must read `the Postgres database: reachable (read-only), migrations current`. Then start the server
(`launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/local.manthan.server.plist`,
`sudo systemctl start manthan-server`, or by hand) and check:

1. Sign in to the console with your usual account and password. Sessions from before the move
   still work, because the signing key did not change.
2. A request with an existing API key answers:
   `curl -s -H "Authorization: Bearer $MANTHAN_API_KEY" <public_url>/v1/models`.
3. **Settings → Feature flags** shows your overrides, **People** your accounts, and the web chat
   your conversations.

Keep the old `data/manthan.db` until you are sure; it is your way back.

## Roll back

The copy did not change the SQLite file, so going back is switching the config back:

1. Stop the server.
2. In `manthan.toml`, remove `url_file` and put back the `sqlite://` `url`.
3. Start the server and sign in.

Anything written while the server ran on PostgreSQL (new accounts, usage, chats) is not in the
SQLite file and is lost when you roll back. Roll back soon, or not at all.

To try again later, drop the PostgreSQL database and start from step 2.

## Back up PostgreSQL from now on

SQLite file copies no longer back anything up. Set up nightly `pg_dump` (or your provider's
backups) as described in [Backups](../backups/#postgresql), and test a restore once.

## How this page was checked

`db copy` was run on a copy of a server's SQLite database (made with `sqlite3 … ".backup …"`)
into a new PostgreSQL 16 database: 42 tables and 3,658 rows, every count and checksum the same; a
second run was refused because the target was no longer empty. An automated test moves a server
the same way: an account, an API key, a flag override and a chat made on SQLite; after the copy
the server on PostgreSQL signs the account in with the same password, accepts the same key and
shows the same flag and chat.
