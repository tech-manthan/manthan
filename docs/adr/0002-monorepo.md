# ADR-0002: One monorepo, one Cargo workspace

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (ARCHITECTURE-PLAN §4, PHASE-0 0.A)

## Context

Server and agent share wire types, config loading, flags and telemetry (ARCHITECTURE-PLAN §0).
Work is done by several AI agents in parallel, each in its own git worktree, under strict path
ownership (docs/phases/README.md §3–4). Contract changes must be visible to everyone in one place,
and a single `just check` must prove the whole tree is green.

## Decision

- One git repository at the project root (`manthan-apps/`), one Cargo workspace (`resolver = "3"`).
- **Flat crate layout under `crates/`**, one crate per concern, named `manthan-<concern>`:
  `manthan-config`, `manthan-flags`, `manthan-protocol`, `manthan-db`, `manthan-telemetry`,
  `manthan-auth`, `manthan-backends`, `manthan-router`, `manthan-gateway`, `manthan-server`
  (binary). Agent crates (`manthan-agent-*`, the `manthan` CLI) join the same `crates/` folder in
  Phase 2.
- Non-Rust parts live beside it: `web/admin` (ADR-0013), `docs/` (`adr/`, `specs/`, `phases/`),
  `scripts/`, `deploy/`, `diagrams/`. Later: `extensions/`, `editor/` (rscode fork as subtree or
  submodule, decided in Phase 6).
- Shared dependency versions live in `[workspace.dependencies]`; crates use `{ workspace = true }`.
  Common metadata (`version`, `edition`, `rust-version`, `license`) is inherited from
  `[workspace.package]`. Lints are set once in `[workspace.lints]`.
- **Ownership:** the root `Cargo.toml`, `Cargo.lock` and CI config are edited only by the phase
  coordinator. Workstreams own their listed paths and request other changes in
  `docs/phases/requests.md`.
- Branches: `ws/<phase>-<letter>-<slug>` in `.worktrees/`; merge to `main` only when `just check`
  is green.
- `just` is the single entry point for common tasks (`just check`, `test`, `run`, `migrate`,
  `diagrams`, `web`).

## Consequences

- Atomic cross-crate changes; one lockfile; one CI pipeline; `cargo deny` sees the full tree.
- Clear crate boundaries make mocking easy (traits in `docs/specs/interfaces.md`), so workstreams
  don't block each other.
- The coordinator is a bottleneck for shared files; accepted for consistency.
- Build times grow with the workspace; mitigated by small crates and caching.
- This **supersedes the folder sketch in ARCHITECTURE-PLAN §4** (`server/`, `agent/` top-level
  folders): crates stay flat under `crates/`.

## Alternatives considered

- **Polyrepo (server, agent, editor separately):** cleaner release boundaries, but protocol types
  would need publishing and version pinning between repos for every change; too slow while the
  contracts are still moving.
- **Nested folders per product (`server/`, `agent/` with their own workspaces):** as sketched in
  §4. Two lockfiles and duplicated tooling; a flat workspace gives the same separation by crate name.
- **One big crate with modules:** fastest to start, but no enforced boundaries and poor
  incremental compile times.
