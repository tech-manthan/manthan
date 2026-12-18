# ADR-0003: HTTP stack: tokio + axum + tower/tower-http; reqwest for upstreams

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (ARCHITECTURE-PLAN §1.1, §1.2, §8.3)

## Context

The gateway serves an OpenAI-compatible API with Server-Sent Events streaming, auth middleware,
CORS, body-size limits, timeouts and rate limits (ARCHITECTURE-PLAN §1.2, §1.6). It also calls
upstream inference servers over HTTP: the local `llama-server` sidecar now (ADR-0004), vLLM/SGLang
and remote OpenAI-compatible APIs later, all of which stream SSE back. Cancelling an upstream
request when the client disconnects must free the inference slot at once (§8.3).

## Decision

- **Runtime:** `tokio` (multi-threaded).
- **Server:** `axum` on `hyper`, with middleware as `tower` layers and `tower-http` for CORS,
  request-body limits, timeouts, request IDs, tracing and sensitive-header redaction.
- **Streaming:** axum SSE responses (`text/event-stream`), framing per `docs/specs/streaming.md`.
  Response compression and buffering are **off** for SSE routes so tunnels (ADR-0014) pass tokens
  through immediately.
- **Client:** `reqwest` with `rustls` (no OpenSSL), streaming bodies, connect/read timeouts from
  config. One shared client per upstream for connection pooling.
- **Cancellation:** the request future owns the upstream stream; when the client drops, the
  future is dropped, which closes the upstream connection. `llama-server` aborts generation on
  disconnect; for backends that don't, the `Backend` implementation sends an explicit cancel.
- **Bind address, ports, CORS origins, limits and timeouts come from config or flags**
  (ADR-0009/0010); nothing is hard-coded. CORS origins derive from `public_url` + `extra_origins`.
- TLS is not terminated by Manthan on the Mac (the tunnel does it, ADR-0014). Native TLS
  (`rustls`, optional ACME) is a later, config-gated option for the self-hosted server tier.

## Consequences

- Mainstream, well-maintained, permissively licensed (MIT) stack; tower layers are reusable in
  tests (`tower::ServiceExt::oneshot`) without a network socket.
- Back-pressure and cancel-on-disconnect fall out of Rust's drop semantics.
- `utoipa` integrates with axum for OpenAPI generation (ADR-0011).
- We are tied to tokio; libraries that need another runtime are out.

## Alternatives considered

- **actix-web:** fast and mature, but its own actor/runtime model; tower middleware ecosystem fits
  better with reqwest/hyper and tonic (if gRPC is ever needed).
- **Raw hyper:** maximum control, too much boilerplate for routing/extractors.
- **poem / salvo / rocket:** smaller ecosystems; less shared middleware.
- **hyper-util client instead of reqwest:** lower level; reqwest already gives pooling, timeouts,
  streaming and rustls.
