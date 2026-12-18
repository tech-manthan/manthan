# ADR-0010: Own feature-flag registry and evaluator, OpenFeature-compatible

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (ARCHITECTURE-PLAN §12, §12.3)

## Context

The user decided that **every setting is a typed, layered, runtime feature flag** (ARCHITECTURE-PLAN
§12): sign-up mode, invites, per-model enablement, limits, privacy, kill switches, and flags pushed
to the agent/CLI/editor. Flags are evaluated on hot paths (every request), must change without a
restart, must show where a value came from, and must be targetable by user, role, plan, org or a
percentage rollout. New behaviour goes behind a flag (docs/phases/README.md §5).

## Decision

- Build an in-house crate, **`manthan-flags`**: registry, evaluator, targeting, change events.
- **Declared in code, typed.** Each flag has: key (dotted, e.g. `auth.signup.mode`), type (bool,
  enum, int, duration, string, list, JSON), default, description, allowed scopes, `client_visible`,
  `restart_required`. Unknown flag keys anywhere (TOML, env, DB, API) are rejected.
- **Resolution order, later wins:** 1 built-in default → 2 `manthan.toml` `[flags.*]` →
  3 env `MANTHAN_FLAG_<KEY>` (dots become `__`, e.g. `MANTHAN_FLAG_AUTH__SIGNUP__MODE`) →
  4 runtime override in the DB (`flag_overrides`, set from admin UI/API/CLI) → 5 targeting rules
  (`flag_rules`: by user, role, plan, org, or % rollout).
- **Evaluation** is in memory from a snapshot (lock-free read, e.g. `arc-swap`), microseconds per
  call. Overrides/rules are reloaded on change: in-process notification on one node; Postgres
  `NOTIFY` or Redis pub/sub adapters in a cluster (later).
- **Percentage rollouts** use stable hashing of `flag key + subject ID` into 10 000 buckets, so a
  user stays in the same bucket across restarts and nodes.
- **Explainability:** every evaluation can return value + source layer + matching rule;
  `manthan flags explain <key> --user <id>` and the admin UI show it.
- **Audit:** every override/rule change writes old → new, actor and time to the audit log.
- **Clients:** `GET /v1/flags` returns only `client_visible` flags evaluated for the caller.
- **OpenFeature:** `manthan-flags` implements the OpenFeature **provider** interface (Rust SDK,
  `open-feature` crate) so the backend can later be swapped for or synced with flagd, Unleash or
  GrowthBook without touching feature code. Internal code uses typed accessors, not string keys.
- **Secrets are never flags.** Boot-time infrastructure stays in config (ADR-0009).
- The Phase 1 catalogue (keys, types, defaults, scopes) is the contract in `docs/specs/flags.md`;
  e.g. `auth.signup.mode` defaults to `invite_only` while testing.

## Consequences

- Consistent, typed, testable switches with kill switches for incidents (`ops.maintenance.enabled`,
  `models.<id>.enabled`, …) and no redeploys to toggle features.
- We own the code: targeting semantics, rule storage and caching must be tested thoroughly
  (property tests for bucketing, precedence tests for layers).
- Every new behaviour costs a flag declaration; flags no longer needed must be removed on purpose.
- `restart_required` flags (e.g. bind-related) are still declared but only applied on restart.

## Alternatives considered

- **Hosted/third-party flag service (LaunchDarkly, ConfigCat):** external dependency and data
  egress; conflicts with "no telemetry" and self-hosting.
- **Self-hosted Unleash / flagd / GrowthBook as the source of truth:** an extra service on a 16 GB
  Mac and network hop per evaluation; kept possible through the OpenFeature interface.
- **Plain config values + restarts:** no runtime change, no targeting, no audit.
- **OpenFeature SDK only, flags as strings:** loses compile-time types and the code-declared
  registry that rejects unknown keys.
