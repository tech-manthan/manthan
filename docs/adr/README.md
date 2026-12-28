# Architecture Decision Records

An ADR records one significant decision: the context, what we chose, what it costs, and what we
rejected. ADRs are **binding**, like the specs in [`../specs/`](../specs/). Where an ADR is more
specific than [`ARCHITECTURE-PLAN.md`](../../ARCHITECTURE-PLAN.md), the ADR wins.

## Index

| # | Title | Status |
|---|---|---|
| [0001](0001-rust.md) | Rust (stable, edition 2024) for server, agent and CLI | Accepted |
| [0002](0002-monorepo.md) | One monorepo, one Cargo workspace | Accepted |
| [0003](0003-http-stack.md) | HTTP stack: tokio + axum + tower/tower-http; reqwest for upstreams | Accepted |
| [0004](0004-llama-server-sidecar.md) | Inference on the Mac via a managed `llama-server` sidecar process | Accepted |
| [0005](0005-database-sqlx.md) | Database: sqlx, SQLite now, Postgres-compatible SQL from day one | Accepted |
| [0006](0006-ids.md) | IDs: UUIDv7 for rows, prefixed public IDs | Accepted |
| [0007](0007-tokens.md) | Tokens: EdDSA access JWTs, rotating opaque refresh tokens, hashed API keys | Accepted |
| [0008](0008-passwords.md) | Passwords: Argon2id with OWASP parameters | Accepted |
| [0009](0009-config.md) | Layered configuration with figment | Accepted |
| [0010](0010-feature-flags.md) | Own feature-flag registry and evaluator, OpenFeature-compatible | Accepted |
| [0011](0011-openapi.md) | OpenAPI 3.1 generated from code with utoipa; hand-written spec is the contract | Accepted |
| [0012](0012-errors.md) | OpenAI-compatible error body on every route | Accepted |
| [0013](0013-admin-ui.md) | Admin web UI: Svelte 5 + Vite SPA embedded in the binary | Superseded by ADR-0019 |
| [0014](0014-exposure.md) | Public exposure: Tailscale Funnel by default, provider switchable in config | Accepted |
| [0015](0015-licenses.md) | Dependency licences: permissive only, enforced by cargo-deny | Accepted |
| [0016](0016-observability.md) | Observability: tracing + OpenTelemetry, Prometheus `/metrics` | Accepted |
| [0017](0017-os-portability.md) | OS portability through one glue crate, `manthan-os` | Accepted |
| [0018](0018-agent-architecture.md) | Agent architecture: headless core behind traits, Codex-shaped protocol | Accepted |
| [0019](0019-web-ui-react.md) | Web UI: React + Vite SPA, TanStack Router/Query/Table, shadcn/ui on Radix, runtime theme | Accepted |
| [0020](0020-organisations-tenancy.md) | Organisations as an optional tenant layer over personal accounts, isolated in the repositories | Accepted |
| [0021](0021-identity-providers.md) | One identity-provider trait for OIDC, social OAuth, SAML and LDAP; Manthan stays the session issuer | Accepted |
| [0022](0022-agent-v1-architecture.md) | App-server speaks the agent protocol's JSON over JSON-RPC; JSON Schema, TypeScript, Kotlin and Python generated from one schema | Accepted |
| [0023](0023-mcp-library.md) | MCP through the official rmcp SDK; our own process start, OAuth and legacy SSE | Accepted |
| [0024](0024-settings-hierarchy.md) | One settings crate with its own layered merge and the source of every value | Accepted |
| [0025](0025-sandbox-per-os.md) | OS sandbox per platform (Seatbelt, bubblewrap or Landlock+seccomp, AppContainer) with a loopback egress proxy | Accepted |
| [0026](0026-extension-formats.md) | Hook, skill, command, agent and plugin formats compatible with other coding agents; signed plugins | Accepted |
| [0027](0027-media-pipeline.md) | Media in Rust crates, pdfium loaded at run time, ffmpeg and whisper as programs | Accepted |

Statuses: **Proposed** (under discussion) · **Accepted** (in force) · **Superseded by ADR-NNNN** ·
**Deprecated** (no longer relevant, nothing replaces it).

## When to write an ADR

- A choice that is expensive to reverse: language, framework, storage, protocol, security scheme.
- Any change to a contract in `docs/specs/` or to a shared trait/type that other workstreams use.
- A dependency licence exception (ADR-0015).

## How to change a decision

Accepted ADRs are not rewritten. To change one:

1. Write a new ADR with the next free number and status **Proposed**. In its Context, say which
   ADR it replaces and why.
2. Get the **user's approval** (docs/phases/README.md §1: changing a contract needs an ADR update
   and the user's approval). Workstream agents raise it via `docs/phases/requests.md`; the
   coordinator presents it.
3. On approval: set the new ADR to **Accepted**; change the old ADR's status line to
   `Superseded by [ADR-NNNN](NNNN-slug.md)` (the only edit allowed to an accepted ADR, besides
   fixing typos and broken links); update the index above and any affected spec.

Small clarifications that don't change the decision (a parameter value inside a documented range,
a link) can be edited in place with a note in the commit message.

## Template

Copy to `docs/adr/NNNN-short-slug.md`, keep it to roughly 30–70 lines.

```markdown
# ADR-NNNN: <decision in a few words>

- **Status:** Proposed | Accepted | Superseded by ADR-NNNN | Deprecated
- **Date:** YYYY-MM-DD
- **Deciders:** <who approved; plan section or request reference>

## Context

<The problem and the forces: requirements, constraints, plan sections. No solution yet.>

## Decision

<What we do, stated concretely: crates, parameters, formats, defaults, what comes from config/flags.>

## Consequences

<What becomes easier, what becomes harder, follow-up work, risks.>

## Alternatives considered

- **<Option>:** <why not.>
```
