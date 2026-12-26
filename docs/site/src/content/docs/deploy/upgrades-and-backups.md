---
title: Upgrades and backups with containers
description: Update Manthan Server in Docker Compose or Kubernetes, roll back, and back up and restore the database, the secrets and the uploaded files.
sidebar:
  order: 7
---

What to back up is the same as without containers ([Backups](../../admin/backups/)): the
database, the JWT signing key, the sealing key, the settings, and uploaded files when
`files.store = "local"`. Models and Valkey need no backup.

A server that started on SQLite moves to the stack's Postgres with `manthan-server db copy`
([Move from SQLite to PostgreSQL](../../admin/sqlite-to-postgres/)).

## Upgrade

The server applies new database migrations when it starts (`database.auto_migrate`, on in the
Compose stack and the chart by default). Migrations only move forward, so **back up the
database before every upgrade**; that backup is also the way back.

### Docker Compose

```bash
cd deploy/compose
# 1. back up (below)
# 2. new images: build from the updated repository, or set the new tags in .env
git pull                                   # when building from source
docker compose --profile cpu build
# 3. replace the containers; Postgres, Valkey and the volumes stay
docker compose --profile cpu up -d
docker compose ps                          # wait for healthy
docker compose exec server-cpu manthan-server doctor --offline
```

The server stops gracefully: it finishes running streams for up to `server.shutdown_grace`
(30 seconds), and Compose waits 45 seconds before it kills it. Compose replaces the server
containers together, so there is a short pause while the new one starts; for upgrades without
a pause use Kubernetes.

### Kubernetes

```bash
helm upgrade manthan deploy/helm/manthan -n <ns> -f my-values.yaml --set image.tag=<new version>-slim
kubectl -n <ns> rollout status deploy/manthan
```

The rollout adds one new pod before it removes an old one (`maxUnavailable: 0`), and a pod
receives traffic only once `/readyz` passes. The first new pod applies the migrations while the
old pods still serve. Read the release notes before an upgrade: when a release says its
migration needs all replicas stopped, scale the gateway to 0 first
(`kubectl -n <ns> scale deploy/manthan --replicas=0`, with `gateway.autoscaling.enabled: false`).

### Roll back

- Same database version (the upgrade had no migration): Compose, set the old image tag and
  `docker compose up -d`; Kubernetes, `helm rollback manthan -n <ns>`.
- The upgrade ran a migration: an older server refuses a newer database. Restore the backup made
  before the upgrade, then start the old version.

## Back up

### Postgres in Docker Compose

```bash
cd deploy/compose
docker compose exec -T postgres pg_dump -U manthan -d manthan --format=custom > manthan-$(date +%F).dump
```

Run it from `cron` or a systemd timer; keep several days. The dump holds password hashes and
sealed secrets: store it encrypted and away from `secrets/`.

### The secrets and settings

`deploy/compose/secrets/`, `deploy/compose/.env` and `deploy/compose/config/`. They change only
when you change them: copy them to a safe place once and after each change. Keep the sealing key
separate from the database dumps.

### Uploaded files

With the default `files.store = "local"` they are in the server's data volume:

```bash
docker run --rm -v manthan_server-data:/data:ro -v "$PWD":/backup ubuntu \
  tar czf /backup/manthan-files-$(date +%F).tgz -C /data files
```

(`manthan_` is the Compose project name.) With several replicas use `files.store = "s3"` and back
up the bucket instead ([File storage](../../admin/file-storage/)).

### Kubernetes

- **CloudNativePG:** configure its backup to object storage (`spec.backup.barmanObjectStore`
  plus a `ScheduledBackup`), which also gives point-in-time recovery. See the CloudNativePG
  documentation.
- **External Postgres:** the provider's backups, or `pg_dump` from a CronJob.
- **The Secret:** keep a copy outside the cluster (or manage it with a secrets manager). Losing
  `sealing-key` makes sealed secrets unreadable; losing `jwt-key` signs everyone out.

## Restore

### Docker Compose

```bash
cd deploy/compose
docker compose --profile cpu stop server-cpu
docker compose exec -T postgres dropdb -U manthan manthan
docker compose exec -T postgres createdb -U manthan manthan
docker compose exec -T postgres pg_restore -U manthan -d manthan --no-owner < manthan-<date>.dump
docker compose --profile cpu start server-cpu
```

Put `secrets/` back first if the machine is new: the restored database needs the same
`sealing_key` (and `jwt_key`, or everyone signs in again).

### Test the restore

Once, and after big changes: start a second stack under another project name, on another
machine or with other ports in its `.env`, restore the dump into it, and sign in.

```bash
COMPOSE_PROJECT_NAME=manthan-restore-test docker compose --profile cpu up -d
```

Stop it with `docker compose down -v` (under the same project name) when you are done; `-v`
deletes that test stack's volumes, not the real ones.
