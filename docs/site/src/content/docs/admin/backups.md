---
title: Backups
description: Back up and restore the Manthan Server data folder and configuration.
sidebar:
  order: 10
---

This page shows what to back up and how to restore it.

## What to back up

- **The data folder** (`data.dir`, default `data`): the SQLite database with its `-wal` and
  `-shm` files, the JWT signing key and `mail.log`.
- **The config file** (`manthan.toml`) and any secret files it points to.

Models do not need a backup: they can be downloaded again. Exclude the models folder from
automatic backups such as Time Machine.

Backups hold password hashes and the signing key. Keep them private.

## Back up

**Safest:** stop the server, copy the whole data folder keeping permissions, start it again.

```bash title="macOS and Linux"
cp -a data <backup-folder>/          # or: rsync -a data <backup-folder>/
```

```powershell title="Windows (PowerShell)"
# with the service stopped (Stop-Service ManthanServer); /COPYALL keeps the ACLs
robocopy "$env:ProgramData\Manthan\data" <backup-folder>\data /E /COPYALL
```

**Without stopping** (SQLite): make a consistent copy of the database, and copy the JWT key
separately:

```bash
sqlite3 data/manthan.db ".backup '<backup-folder>/manthan.db'"
```

With PostgreSQL (`database.url = "postgres://..."`) use `pg_dump`.

## Restore

1. Stop the server.
2. Put the files back with the same owner and permissions (folder 0700, files 0600).
3. Start the server and run `manthan-server --config <config> doctor`.
