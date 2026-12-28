# ADR-0022: App-server speaks the agent protocol's JSON over JSON-RPC; types generated from one schema

- **Status:** Accepted
- **Date:** 2026-12-29
- **Deciders:** coordinator (Phase 4.0 contract step), within ARCHITECTURE-PLAN §2.2, §10

## Context

Phase 4 adds a JSON-RPC app-server so the VS Code extension, the editor and SDKs drive the same
engine as the CLI. Codex's app-server shows the shape (thread/turn/item, approvals as server
requests). Open questions: a second set of wire types or the protocol crate's own; camelCase like
Codex or our snake_case; how TypeScript, Kotlin and Python types are produced and kept in step.

## Decision

- JSON-RPC 2.0 over stdio, loopback WebSocket (bearer token from a 0600 file) and an owner-only
  local socket / named pipe. Line-delimited JSON; one WebSocket text frame per message; 16 MiB cap.
- Payloads are `manthan-agent-protocol` JSON unchanged; events travel as one `thread/event`
  notification carrying an `EventEnvelope`; every `Op` reachable through `thread/op`, with
  named shortcuts for the common ones. Method names copy Codex's style; field names do not.
- `PROTOCOL_VERSION` `MAJOR.MINOR`, same major required, clients ignore the unknown.
- JSON Schema from the Rust types with `schemars` (behind a `schema` feature); TypeScript,
  Kotlin and Python generated from that schema by an in-repo generator; generated files committed
  and checked in CI, plus a compatibility check against the last released schema.
- Contract: `docs/specs/app-server.md`; crate `manthan-app-server`.

## Consequences

- One source of truth; the stream-json output of `manthan exec` and the app-server events are
  the same bytes, so tests and fixtures are shared.
- Clients from the Codex world need a renaming adapter; we accept that.
- The generator is our code to maintain (small: objects, tagged unions, optionals, strings).

## Alternatives considered

- **Own camelCase wire types mirroring Codex:** a second type set to keep in step; no client needs it yet.
- **ts-rs / specta for TypeScript:** covers TypeScript only; Kotlin and Python would still need a schema path.
- **gRPC / Cap'n Proto:** heavier toolchains for editor clients that speak JSON already.
