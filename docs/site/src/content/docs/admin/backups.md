---
title: Backups
description: Back up and restore Manthan Server - SQLite or PostgreSQL, uploaded files in a folder or a bucket, the config and the keys - and test the restore.
sidebar:
  order: 12
---

This page shows what to back up, how, and how to restore it. A backup you have never restored is
a hope, not a backup: try the restore once (on another machine or into a new database), as in
[Test the restore](#test-the-restore).

## What to back up

| Part | Where | Needed for |
|---|---|---|
| **Database** | SQLite: `data/manthan.db` with its `-wal` and `-shm` files. PostgreSQL: the database in `database.url` | everything: accounts, keys, usage, flags, audit, file records |
| **Uploaded files** | `files.store = "local"`: `data/files` (or `files.dir`). `"s3"`: the bucket | downloading uploaded files |
| **JWT signing key** | `data/jwt-ed25519.pem`, or `auth.jwt.key_file` | without it every signed-in session ends (people sign in again) |
| **Sealing key** | `secrets.sealing_key_file` (or the variable) | **without it** authenticator apps, identity-provider secrets and other sealed secrets cannot be opened again |
| **Config** | `manthan.toml` and every `*_file` it names (database URL, SMTP password, Valkey URL, S3 secret) | starting the same server again |

Not needed: models (download them again; exclude `backends.models_dir` from automatic backups such
as Time Machine), `mail.log`, and Valkey (it holds nothing that is not rebuilt; see
[Valkey](../valkey/)).

Backups hold password hashes, the signing key and the sealing key. Keep them private (mode 0600,
encrypted when they leave the machine), and keep the sealing key **separately** from the database
dump as well, so one stolen copy is not enough to open the sealed secrets.

## SQLite (one server)

**Safest:** stop the server, copy the whole data folder keeping permissions, start it again.

```bash title="macOS and Linux"
cp -a data <backup-folder>/          # or: rsync -a data <backup-folder>/
```

```powershell title="Windows (PowerShell)"
# with the service stopped (Stop-Service ManthanServer); /COPYALL keeps the ACLs
robocopy "$env:ProgramData\Manthan\data" <backup-folder>\data /E /COPYALL
```

**Without stopping:** make a consistent copy of the database, and copy the rest separately:

```bash
umask 077
sqlite3 data/manthan.db ".backup '<backup-folder>/manthan.db'"
cp -a data/jwt-ed25519.pem data/files <backup-folder>/
```

## PostgreSQL

Moving a server from SQLite to PostgreSQL is a copy, not a restore: see
[Move from SQLite to PostgreSQL](../sqlite-to-postgres/).

### Nightly dumps

`pg_dump` makes a consistent copy while the servers keep running. The custom format (`-Fc`) is
compressed and lets `pg_restore` pick tables:

```bash
umask 077
pg_dump --format=custom --file="manthan-$(date +%F).dump" "postgres://manthan@db.internal:5432/manthan"
```

Run it from cron or a systemd timer, keep several days, and copy the dumps off the machine. Put
the password in `~/.pgpass` (mode 0600), not on the command line.

### Point-in-time recovery

A dump loses everything after it was made. To restore to any moment (just before a mistake),
keep the write-ahead log too:

- **Managed Postgres** (AWS RDS and Aurora, Google Cloud SQL, Azure, Neon, Supabase, Crunchy
  Bridge): turn on automated backups with point-in-time recovery and choose the retention; restore
  through the provider's console to a new instance, then point `database.url` at it.
- **Your own Postgres:** use a tool that takes base backups and archives the WAL, such as
  [pgBackRest](https://pgbackrest.org) or [Barman](https://pgbarman.org), or Postgres's own
  `pg_basebackup` with `archive_mode = on` and an `archive_command`. Restore with
  `recovery_target_time = '<time>'`.

Point-in-time recovery restores the database only: restore the files and keys from a copy made at
about the same time (files uploaded later are simply missing; files deleted later come back as
orphans that nothing points to, which is harmless).

## Uploaded files

- **Local folder** (`data/files`): copy it with the data folder, as above. Files are written once
  and never changed, so `rsync -a` copies only new ones.
- **Bucket** (`files.store = "s3"`): turn on the provider's versioning or replication, or copy the
  bucket regularly with `rclone sync` or `aws s3 sync` to another bucket or provider. Keep the copy
  private.

## Config and keys

Copy `manthan.toml`, the JWT key, the sealing key and the secret files whenever they change. They
change rarely, so a copy in your password manager or secrets store works well.

## Restore

1. Stop every server (all replicas).
2. **Database.**
   - SQLite: put `manthan.db` back into the data folder (remove any old `-wal` and `-shm` files).
   - PostgreSQL: restore into a new, empty database owned by the server's user, then point
     `database.url` at it (or rename the databases):

     ```bash
     createdb --owner=manthan manthan_restored
     pg_restore --no-owner --role=manthan --exit-on-error \
       --dbname="postgres://manthan@db.internal:5432/manthan_restored" manthan-2027-01-15.dump
     ```
3. **Files:** put `data/files` back, or the bucket's objects (same names).
4. **Keys and config:** put back the JWT key, the sealing key and `manthan.toml` with the same
   paths, owner and permissions (folder 0700, files 0600).
5. If the backup is from an older version, run `manthan-server --config <config> migrate` with the
   current binary.
6. Run `manthan-server --config <config> doctor`, then start the servers.

## Test the restore

Do this once after setting up backups, and after big changes. On a spare machine (or the same
one, with another port and data folder):

1. Restore the newest backup as above, into a **new** database and a new data folder, with a copy
   of the config that points at them and binds another port.
2. `doctor` must show the database reachable with migrations current, and the data folder private.
3. Start the server, sign in with a real account, and download one uploaded file. It must match.
4. Stop it and delete the test copy.

This is how the steps on this page were checked: a PostgreSQL 16 database with one account and
one uploaded file was dumped with `pg_dump --format=custom`, the files folder, keys and config
were packed with `tar`, and everything was restored into a new database with `pg_restore
--no-owner` and a new folder. `doctor` reported the database reachable and migrations current, the
account signed in, and the downloaded file was byte-for-byte the same.
