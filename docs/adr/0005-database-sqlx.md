# ADR-0005: Database: sqlx, SQLite now, Postgres-compatible SQL from day one

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (ARCHITECTURE-PLAN §1.1, §1.5)

## Context

On the Mac (tier 1) Manthan is a single process with a handful of users; a file database is
enough and needs no extra service. From tier 2/3 (single server, cluster) it must run on Postgres
with stateless gateways in front (ARCHITECTURE-PLAN §1.5). Switching should be a config change
(`[database] url`), not a rewrite. Data: users, credentials, sessions, API keys, invites,
waitlist, plans, models, flags, usage events, audit log, email/device tokens (PHASE-0 0.C).

## Decision

- Use **`sqlx`** (async, no ORM) with the **SQLite** driver now and the **Postgres** driver later.
  The database URL comes from config/secrets (ADR-0009), never hard-coded.
- **One migration set** in `crates/manthan-db/migrations/` (`0001_init.sql` onward) that must
  apply cleanly on both SQLite and Postgres. Migrations are forward-only, numbered, run by
  `manthan-server migrate` / `just migrate` (sqlx-cli). Never edit a merged migration.
- **Portable SQL only.** Allowed: standard DDL, `CHECK`, `UNIQUE`, foreign keys,
  `INSERT ... ON CONFLICT ... DO UPDATE`, `RETURNING`, standard aggregate functions.
  Not allowed: `AUTOINCREMENT`/`SERIAL` keys (IDs are app-generated, ADR-0006),
  `INSERT OR REPLACE`, SQLite type affinity tricks, `PRAGMA` in migrations, Postgres-only types
  (`JSONB`, arrays, `ENUM`), backend-specific JSON functions in queries.
- Column conventions (details in `docs/specs/db-schema.md`): primary keys are UUIDv7 (ADR-0006);
  timestamps are UTC; booleans and enums are stored portably (e.g. `CHECK` constraints on
  `TEXT`); JSON blobs, when needed, are `TEXT` parsed in Rust; soft-delete via `deleted_at` where
  the spec says so.
- SQLite runs in WAL mode with foreign keys enabled and a busy timeout, set on connection by the
  pool, not in migrations.
- All access goes through **repository traits** in `manthan-db` (`docs/specs/interfaces.md`), so
  other crates never write SQL and tests can use in-memory fakes or a temp SQLite file.
- CI runs the migrations against SQLite **and** Postgres (PHASE-0 exit criterion 2).

## Consequences

- Zero-ops database on the Mac; a clear path to Postgres for clusters.
- Some features are off-limits (JSONB indexes, `LISTEN/NOTIFY` in core paths); where a cluster
  needs them (e.g. flag change events), they sit behind an optional, Postgres-only adapter.
- SQLite has one writer at a time; usage events must be batched so they don't contend with auth
  writes. Acceptable at 2–4 simultaneous users (§9.4).
- Open for Phase 1: compile-time-checked `query!` macros need a database or offline metadata per
  backend; choose between per-backend repository implementations and the `sqlx::Any` driver.

## Alternatives considered

- **SeaORM / Diesel:** ORMs ease cross-database work, but add abstraction and (Diesel) sync APIs;
  sqlx with plain SQL keeps queries visible and reviewable.
- **Postgres only, even on the Mac:** one dialect, but an extra service to install and keep up on
  a laptop for a few users.
- **SQLite only (with Litestream or libSQL):** simple, but blocks the stateless multi-gateway tier.
- **Embedded KV stores (sled, redb):** no SQL, no migrations story, poor fit for admin queries.
