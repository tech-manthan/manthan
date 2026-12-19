# ADR-0009: Layered configuration with figment

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (ARCHITECTURE-PLAN §1.4, §12.1)

## Context

Manthan must run unchanged on a laptop, a single server and a cluster (ARCHITECTURE-PLAN §1.5).
Every URL, port, path and model name comes from config, never from code (CLAUDE.md). Some settings
are infrastructure that is read at start-up (bind address, database URL, model files); behaviour
that should change at runtime is a feature flag instead (ADR-0010). Secrets must never be in the
TOML file or in git (§1.4, §12.3).

## Decision

- Load config with **`figment`** into typed `serde` structs in `manthan-config`.
- **Layers, later wins:** built-in defaults (in code) → `manthan.toml` → `MANTHAN_*` environment
  variables → CLI flags (`clap`).
- Config file path: `--config <path>`, else `MANTHAN_CONFIG`, else `./manthan.toml`; a missing file
  is fine (defaults + env), an unreadable or invalid one is a start-up error.
- Env mapping: `MANTHAN_` prefix, `__` separates nesting levels, e.g. `MANTHAN_SERVER__BIND`,
  `MANTHAN_DATABASE__URL`. The `MANTHAN_FLAG_` prefix is **reserved for feature flags**
  (ADR-0010, e.g. `MANTHAN_FLAG_AUTH__SIGNUP__MODE`) and is ignored by the config loader.
- **Strict:** unknown keys are rejected at start-up with the key path and the file/env source
  (`deny_unknown_fields`), so typos never fail silently. All values are validated after merge
  (URLs parse, paths exist, numbers in range); errors list every problem, not just the first.
- **Secrets** (JWT signing key, SMTP password, OAuth client secrets, DB password) come only from
  env vars or `*_file` paths (e.g. `MANTHAN_AUTH__JWT__KEY_FILE`); the loader refuses secrets found
  in the TOML. Secret values are wrapped in a redacting type so they never appear in logs or
  `manthan doctor` output.
- `public_url` is the single source for externally visible URLs; OAuth redirect URIs, e-mail
  links, CORS origins, the cookie `Secure` rule and passkey RP ID are derived from it (§12.1).
- `manthan-server config show` prints the merged config with the source of each value and secrets
  redacted. In Phase 1 config changes take effect on restart (runtime changes go through flags); keys that
  could later become reloadable are marked in `docs/specs/config.md`.
- **Config vs flags:** boot-time infrastructure is config; anything an admin may change at runtime
  or target to users is a flag. A setting is never both.
- The full key list, types, defaults and env names are the contract in `docs/specs/config.md`.

## Consequences

- One mechanism across Mac, Docker and Kubernetes (env vars and mounted secret files fit both).
- Strict parsing means upgrades that remove keys need a migration note.
- The `MANTHAN_` / `MANTHAN_FLAG_` split must be enforced and tested so a flag env var is never
  mistaken for a config key.

## Alternatives considered

- **`config` crate:** similar layering, weaker error provenance than figment's metadata.
- **Hand-rolled TOML + env parsing:** more code, worse errors.
- **Everything as flags, no config file:** flags need the database, which needs config to connect;
  boot-time settings must exist before flags are available.
- **YAML or JSON config:** TOML is the Rust ecosystem norm and is what §1.4 uses.
