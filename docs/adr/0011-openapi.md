# ADR-0011: OpenAPI 3.1 generated from code with utoipa; hand-written spec is the contract

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (PHASE-0 table)

## Context

Phase 1 is built by several agents in parallel against a written API contract
(`docs/specs/api.md`, PHASE-0 0.C). Clients (OpenAI SDKs, the `manthan` CLI, the admin SPA, the VS
Code extension later) need an accurate machine-readable description. Documentation written by
hand drifts from code; documentation generated from code is only as good as the code.

## Decision

- **The contract is `docs/specs/api.md`** (written in 0.C, approved by the user at 0.X). Changing it
  needs an ADR/spec update and the user's approval.
- The server generates an **OpenAPI 3.1** document from the Rust handlers and `manthan-protocol`
  types with **`utoipa`** (axum integration), so the schema always reflects the real types.
- The generated document is checked into the repo as a snapshot (path fixed in Phase 1, e.g.
  `docs/specs/openapi.json`); a test regenerates it and fails on any diff, so API changes show up
  in review. A second check compares the path/method/status list against `api.md`.
- The live document is served at `/openapi.json` (fixed path, `docs/specs/api.md`) and needs a
  valid access token unless the flag `api.openapi.public` is on (default off; threat model); an interactive viewer is optional and also flag-gated.
- OpenAI-compatible routes (`/v1/chat/completions`, `/v1/completions`, `/v1/embeddings`,
  `/v1/models`) must stay wire-compatible with OpenAI: fixtures of real OpenAI JSON
  (`crates/manthan-protocol/tests/fixtures/`) are the reference, and our OpenAPI must not be
  "fixed" in ways that break existing SDKs.

## Consequences

- One source of truth in code, one human-readable contract, and a test that ties them together.
- `utoipa` annotations add some boilerplate to handlers and types.
- Client code (TypeScript for the admin UI, later the VS Code extension) can be generated from the
  snapshot.
- Free-form/extensible OpenAI fields (e.g. extra sampling params passed through to llama-server)
  need explicit `additionalProperties` handling in schemas.

## Alternatives considered

- **Spec-first (hand-written OpenAPI YAML) + code generation of server stubs:** strong contract,
  but Rust server generators are immature and fight axum idioms.
- **`aide`:** also generates OpenAPI from axum; smaller community than utoipa.
- **No OpenAPI, Markdown only:** fine for humans, nothing for tooling or drift checks.
- **OpenAPI 3.0:** 3.1 aligns with JSON Schema 2020-12, which matches `response_format` JSON
  schemas and tool definitions.
