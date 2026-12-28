# ADR-0023: MCP through the official rmcp SDK; our own process start, OAuth and legacy SSE

- **Status:** Accepted
- **Date:** 2026-12-29
- **Deciders:** coordinator (Phase 4.0 contract step), within ARCHITECTURE-PLAN §7.1

## Context

The agent needs a full MCP client (stdio, streamable HTTP, legacy SSE, OAuth, elicitation,
sampling, resources, prompts, list-changed) and an MCP server mode. The gateway already has a
small HTTP-only client of its own for web chat connectors.

## Decision

- Use `rmcp` 3.17 (Apache-2.0, the official Rust SDK) for protocol types, the client and server
  handlers, the stdio/async-read-write transports and the streamable HTTP client over the
  workspace `reqwest`.
- Start stdio servers ourselves (through the OS sandbox, with process-tree kill) and hand rmcp the
  pipes; do not enable `transport-child-process` (pulls process-wrap and an extra nix).
- OAuth 2.1 (metadata discovery, dynamic registration, PKCE, loopback redirect, refresh) is our
  code on reqwest/sha2/rand; rmcp's `auth` feature is off (oauth2 5 pulls unmaintained chrono).
- Legacy SSE is our small client on the providers' SSE decoder.
- `manthan-mcp` hides rmcp behind `McpClient`/`McpConnector` so core and tests never see it.
  The gateway's client stays as it is for now; moving it onto `manthan-mcp` is a later request.

## Consequences

- Spec conformance follows the SDK; we track its releases (it moves fast; pinned minor).
- New build script (rmcp's sets git hooks only in its own repository) reviewed in deny.toml.

## Alternatives considered

- **Own implementation everywhere:** the gateway's client shows it works for tools over HTTP, but
  the full client and server mode is a large surface to keep current with the spec.
- **rmcp with `auth`:** fails cargo deny (unmaintained chrono) and duplicates rand/sha2.
