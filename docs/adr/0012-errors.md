# ADR-0012: OpenAI-compatible error body on every route

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (PHASE-0 table)

## Context

Existing OpenAI SDKs and tools must work against `/v1/*` unchanged; they parse errors in OpenAI's
shape and map HTTP status codes to exception types (e.g. 401 → authentication, 429 → rate limit,
with retry on 429/5xx). Admin and auth routes are used by our own SPA and CLI, which benefit from
the same parser. Errors also cross a public boundary, so they must not leak internals.

## Decision

- Every error response, on `/v1/*`, `/auth/*` and `/admin/*`, has this body:

```json
{ "error": { "message": "Human-readable text", "type": "invalid_request_error", "code": "model_not_found", "param": "model" } }
```

  - `message`: safe for end users, no stack traces, SQL, file paths or upstream internals.
  - `type`: a small fixed set aligned with OpenAI (e.g. `invalid_request_error`,
    `authentication_error`, `permission_error`, `not_found_error`, `rate_limit_error`,
    `server_error`), plus Manthan types only where none fits.
  - `code`: stable machine-readable string (`snake_case`), or `null`.
  - `param`: the offending request field, or `null`.
- **HTTP status** follows OpenAI conventions: 400 invalid request, 401 missing/invalid credentials,
  403 not allowed, 404 unknown resource/model, 409 conflict, 413 body too large, 422 semantic
  validation, 429 rate/quota/queue full (with `Retry-After`), 500 internal, 502/503 backend
  unavailable or loading, 504 upstream timeout.
- The complete table of `(status, type, code, when)` is the contract in `docs/specs/errors.md`;
  adding a code means adding a row there.
- **In Rust:** one error enum in `manthan-protocol` maps to status + body; handlers return it via
  `IntoResponse`. Internal errors are logged with full detail and the request ID; the client gets a
  generic `server_error` message plus the request ID (`x-request-id` header).
- **Mid-stream errors** (after SSE headers are sent) are delivered as one SSE `data:` event carrying
  the same `{ "error": … }` object, then the stream ends; exact framing in
  `docs/specs/streaming.md`.
- Auth errors are deliberately vague where detail would help attackers (e.g. login says "invalid
  email or password", never which one).

## Consequences

- OpenAI SDKs show correct exception types and retry behaviour against Manthan.
- One error parser for the admin UI, CLI and agent.
- We must map llama-server/vLLM errors into this shape and never pass their bodies through raw.

## Alternatives considered

- **RFC 9457 Problem Details (`application/problem+json`):** a good standard, but OpenAI SDKs don't
  parse it; using two shapes (one for `/v1`, one for admin) doubles client work.
- **Pass-through of upstream backend errors:** leaks internals and differs per backend.
- **Custom envelope (`{ ok, data, error }`):** non-standard; breaks SDK compatibility.
