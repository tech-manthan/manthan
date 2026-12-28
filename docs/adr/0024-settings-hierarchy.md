# ADR-0024: One settings crate with its own merge over typed files

- **Status:** Accepted
- **Date:** 2026-12-29
- **Deciders:** coordinator (Phase 4.0 contract step), within ARCHITECTURE-PLAN §11.5, §12.3

## Context

Phase 2 read user/project/local `settings.json` inside `manthan-permissions`. Phase 4 adds
managed and org layers, CLI overrides, plugin layers, hooks, sandbox rules, plugin and MCP
approvals; several crates need the merged result with the source of each value.

## Decision

- New leaf crate `manthan-settings`: the typed `SettingsFile` (camelCase, unknown keys are
  errors), the source order Managed > Org > CliFlag > Local > Project > User > Plugin, and our own
  `Layers::merge` into `EffectiveSettings` with `Sourced<T>` values: scalars first-set wins,
  lists merged with sources, maps per key, managed-only locks, trust filtering of project layers.
- `config.toml` (figment, per-machine) keeps the on/off switches; settings can never turn on what
  config has off. Org policy arrives as client-visible server flags plus an optional policy body.
- Spec: `docs/specs/agent-settings.md`.

## Consequences

- Every rule shown in `/permissions` and `/status` can name its file. One place to add a key.
- `manthan-permissions` must move its loader onto the new crate (4.B, request 361); until then the
  old loader rejects the new keys.

## Alternatives considered

- **figment for settings too:** its merge is per key without list provenance or locks.
- **config-rs:** same limits, another dependency.
