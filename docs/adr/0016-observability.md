# ADR-0016: Observability: tracing + OpenTelemetry, Prometheus `/metrics`

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** project owner (ARCHITECTURE-PLAN §1.2, §1.6, §8.3)

## Context

The gateway must be tuned and debugged under load: TTFT, inter-token latency, tokens/s, queue
wait, KV-cache use, p50/p95/p99 (ARCHITECTURE-PLAN §8.3). Admin actions need an audit trail
(§1.6). At the same time Manthan promises **privacy**: prompt/response logging is off by default
and there is **no telemetry** sent anywhere unless the operator enables it (§1.6, §12.3).

## Decision

- **Logs and spans:** the `tracing` ecosystem everywhere (`tracing`, `tracing-subscriber`),
  configured in `manthan-telemetry`. Output: human-readable on a terminal, JSON lines when run as
  a service; level from config/flag `ops.log_level`, changeable at runtime.
- Every request gets a request ID (`x-request-id`, `req_…`, ADR-0006) recorded on its span and
  returned as a response header, so a user's error report can be matched to the server logs.
- **Traces:** OpenTelemetry via `tracing-opentelemetry` + OTLP exporter, **off by default**;
  enabled only by setting an OTLP endpoint in config. No default collector, no phoning home.
- **Metrics:** Prometheus text format at **`/metrics`**, names prefixed `manthan_`, base units in
  names (`_seconds`, `_bytes`, `_total`). Phase 1 minimum: HTTP requests by route/status, request
  duration, TTFT, inter-token latency, tokens in/out, queue depth and wait, active streams,
  sidecar up/restarts, model load time, auth failures. Sidecar `llama-server --metrics` is scraped
  or re-exported under Manthan's names. Exact crate (`metrics` + Prometheus exporter, or OTel
  metrics) is chosen in Phase 1 against this contract.
- **Label hygiene:** no user IDs, e-mails, API keys or prompts as metric labels (cardinality and
  privacy); model ID and plan are allowed.
- **Privacy:** prompts and completions are never logged unless `privacy.log_prompts` is on (default
  off). Secrets and auth headers are redacted by a `tower-http` layer and the config secret type.
- **Audit log** is separate from tracing: admin and security events (flag changes, invites, key
  create/revoke, role changes, login failures, refresh-token reuse) are written to the `audit_log`
  table, append-only, and visible in the admin UI.
- `/healthz` (process alive) and `/readyz` (DB reachable, at least one model ready or loadable on demand, per `docs/specs/api.md`) are separate
  from `/metrics`. Whether `/metrics` is reachable through the public tunnel is a flag/config
  decision (default: not public; threat model).

## Phase 1 implementation (request 62)

Metric names and labels, as registered in `crates/manthan-telemetry/src/metrics.rs` (the router
and backends record the queue and cancel metrics through the `metrics` macros):

| Metric | Type | Labels |
|---|---|---|
| `manthan_http_requests_total` | counter | `method`, `route`, `status` |
| `manthan_http_request_duration_seconds` | histogram | `method`, `route` |
| `manthan_requests_total` | counter | `model`, `endpoint`, `status` |
| `manthan_tokens_in_total`, `manthan_tokens_out_total` | counter | `model` |
| `manthan_ttft_seconds`, `manthan_inter_token_seconds`, `manthan_request_duration_seconds` | histogram | `model` |
| `manthan_active_streams` | gauge | `model` |
| `manthan_queue_depth` | gauge | `model` |
| `manthan_queue_wait_seconds` | histogram | `model` |
| `manthan_cancel_seconds` | histogram | `model` |
| `manthan_model_load_seconds` | histogram | `model` |
| `manthan_backend_up` | gauge | `model` |
| `manthan_backend_state` | gauge (1 for the current state) | `model`, `state` |
| `manthan_backend_restarts_total` | counter | `model` |
| `manthan_stream_disconnects_total` | counter | `model`, `phase` |
| `manthan_rate_limited_total` | counter | `model` (`none` before a model is known), `code` |
| `manthan_auth_failures_total` | counter | `code` |
| `manthan_usage_events_dropped_total`, `manthan_audit_failures_total` | counter | none |
| `manthan_mail_sent_total` | counter | none |
| `manthan_mail_failed_total` | counter | `reason` (`connect`, `timeout`, `tls`, `auth`, `temporary`, `rejected`, `invalid`); counted once per mail given up on, after its retries |

Server v1 added these, recorded through the global `metrics` recorder by `manthan-backends` and
the gateway, without help text (registering them in `manthan-telemetry` is left for later; it
needs `worker`, `kind` and `mode` in the allowed labels of the no-user-labels test, and worker
names are machine names an admin chose):

| Metric | Type | Labels |
|---|---|---|
| `manthan_route_decisions_total` | counter | `model`, `reason` (the routing reason, or `no_worker` / `no_kv_room` when nothing could take it) |
| `manthan_fallbacks_total` | counter | `model` (the one that failed), `kind` (`model`: another model answered; `worker`: another worker) |
| `manthan_tool_calls_normalised_total` | counter | `mode` (`whole`, `stream`) |
| `manthan_worker_up` | gauge | `worker` |
| `manthan_worker_kv_usage` | gauge | `worker` |

`route` is the matched route template and `model` a configured model name: anything else
(unknown paths, model names a client made up) is labelled `other`, so clients cannot grow the
label sets. Logs go to **stderr**. An OTLP `http` endpoint without a path gets `/v1/traces`.
Prompts never go to OTLP, even with the flag `privacy.log_prompts` on (they may go to the log
only).

## Consequences

- One instrumentation API across server and agent; vendor-neutral export (any OTLP backend,
  Prometheus/Grafana later in the cluster tier).
- Zero external data flow by default, consistent with the privacy promise.
- Instrumentation costs a little CPU per request; spans on the per-token path must be avoided
  (record token timings as metrics/events, not one span per token).

## Alternatives considered

- **`log` + `env_logger`:** no structured spans or async context.
- **Vendor SDKs (Datadog, Sentry) built in:** violates "no telemetry" and adds lock-in; operators
  can still point OTLP at those vendors.
- **StatsD/push metrics:** needs an agent; Prometheus pull fits k8s and a local Grafana.
- **Audit via logs only:** logs rotate and are not queryable from the admin UI.
