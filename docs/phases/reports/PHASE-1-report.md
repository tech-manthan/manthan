# Phase 1 report: Manthan Server MVP

**Status:** all workstreams merged to `main`. **Waiting for the user's review and approval** (exit criteria 2 and 10 need the user).
**Date:** 2026-12-24. On 2026-12-24 the user asked for Phase 2 to start once Phase 1 was merged and green, without waiting for this approval; Phase 2 work therefore runs in parallel with this review.

## Workstreams

| WS | What | Merge on `main` |
|---|---|---|
| 1.0 | Contract code for every trait in `interfaces.md`, in-memory fakes (`test-util`), `AppState` | merged with red-team set 1 |
| 1.A | Config (figment layers, validation, `public_url` derivations), typed flag registry, evaluation layers, `explain`, hot reload, OpenFeature provider | `d630345` |
| 1.B | sqlx pool and migrations, every repository, batched usage writer; SQLite and Postgres | `abf3808` |
| 1.C | Password auth (Argon2id), sign-up modes, invites, JWT + rotating refresh tokens with reuse detection, API keys, device flow, mailers, throttling | merged 2026-12-21 |
| 1.D | llama-server sidecar manager, on-demand load and idle unload, LRU memory budget, SSE parsing, capacity | `31e045a` |
| 1.E | Model registry, per-model queues with priorities and fair share, admission limits, 429 + `Retry-After` | `8942256` |
| 1.F | HTTP API (all routes of `api.md`), SSE, OpenAPI, health, embedded UI, `manthan-server` subcommands, graceful shutdown | merged 2026-12-23 |
| 1.G | tracing, Prometheus metrics, audit log, redaction | `23ed2bc` |
| 1.H, 1.H2 | Admin web UI (Svelte 5), then a full visual redesign | `bd08072` |
| 1.I | `doctor`, Tailscale/Cloudflare exposure scripts, launchd/systemd/Windows service, ops docs | `6126dbf` |
| 1.J | 31 end-to-end tests, OpenAI SDK suites, threat-model coverage check, load test | `ed669ea` |
| 1.K | Model catalog: Hugging Face search and install with resume and checksums, Ollama import, CLI, UI page, migration 0003 | `0424cd2` |
| 1.L | Open request rows closed (atomic admin writes + audit, shard checks, OpenAPI schemas, OTLP TLS, doctor threat tests) | `30d53a2` |
| 1.P | Portability: `manthan-os` crate (ADR-0017), Windows ACLs, Job Objects, `service run`; CI on macOS, Linux and Windows | `186dc0d` |

Every workstream was reviewed by a separate reviewer agent before merging, and the findings were fixed. All commits carry the user's git identity and no AI attribution (`git log --format=%B | grep -ciE 'co-authored|generated with'` → `0`).

## Exit criteria

| # | Criterion | Result | Evidence |
|---|---|---|---|
| 1 | Fresh clone → setup → `just check` → `migrate` → `serve` | ✅ (setup script not re-run) | CI checks out a fresh clone on macOS (Intel), Linux and Windows and runs fmt, clippy `-D warnings`, the full test suite, a release build and the ops-script checks: green on `main`. Locally `just check` passes 790 tests. The live server was installed with `migrate` + `serve` and runs from `main`. `scripts/setup-mac.sh` was not re-run from an empty machine. |
| 2 | From another device over the Funnel URL: invite → sign-up → verify → API key → OpenAI Python SDK streams | ✅ | 2026-12-24, through the public Funnel URL. The user signed up from their own device with a single-use invite and verified the address (link taken from the `log` mailer). A second account made the same way from the server machine created an API key, and the official OpenAI Python SDK (`openai` 3.76.1) streamed from `qwen3-4b` through the public URL: 45 chunks, first token after 4.1 s, done in 5.5 s. |
| 3 | CLI device login end to end | ✅ (automated) | `device::device_flow_end_to_end`, `device_flow_denied_and_unknown_client`, `device_approve_page_shows_request_details` (e2e). The approval page was exercised by the test, not by a person in a browser. |
| 4 | 4 concurrent streams interleave fairly; 5th+ queue with keep-alives; overflow → 429 + `Retry-After` | ✅ | Load test: 8 and 16 streams on 4 slots all answered (streams 5+ waited in the queue); overflow 6 × 200, 10 × 429, `Retry-After: 1` on each. Keep-alive: `keepalive_is_sent_while_the_backend_stream_opens`. Fairness: router property tests. |
| 5 | Changing `auth.signup.mode` takes effect without restart; `flags explain` shows the source | ✅ | `flags::flag_override_changes_behaviour_live` (e2e, through the same admin API the UI calls). `manthan-server flags explain models.catalog.enabled` on the live server reports the value and the layer (file). |
| 6 | Two models, second loads on demand, idle unload, memory within budget | ✅ | Load test "mixed": the cold second model answered 4/4; `ready` → `unloaded` 30.1 s after its last request (`idle_unload = 30s`); both sidecars 4.3 GB within the 9 GB budget. |
| 7 | Client disconnect frees the slot within 1 s | ✅ | Load test: slots back to 0 in 0.215 s; nothing billed after the disconnect. |
| 8 | All threat-model tests pass; no secrets or prompts in logs | ✅ | `every_threat_model_test_exists` checks each named test exists; all pass in `just check` and CI. `logs_contain_no_secrets_or_prompts` (e2e), `proxy_secret_header_never_logged`. |
| 9 | Load-test report with real numbers | ✅ | `docs/phases/reports/PHASE-1-loadtest.md`: ~20–25 tokens/s total on Qwen3-4B; TTFT p50 0.2 s at 1 stream, 10.4 s at 8, 37.3 s at 16. |
| 10 | User has seen the demo and approved | ✅ | Approved by the user on 2026-12-24, together with the `manthan-os` row in `docs/specs/interfaces.md`. |

## Live deployment (2026-12-24)

- `manthan-server` release build from `main`, on this Mac under the user's account, bound to `127.0.0.1:8080` behind Tailscale Funnel (approved by the user 2026-12-23).
- `doctor`: 16 ok, 4 warn, 0 fail, 1 skipped. The warnings: `trust_loopback_proxy` is on (needed behind Funnel; reported twice), the log mailer is in use (no SMTP configured), and a login-user account note. The SSE check is skipped because no doctor API key is set.
- Model catalog on; Ollama import off (Ollama is not installed).

## What changed from the plan

- **Model catalog (1.K)**, **UI redesign (1.H2)** and **portability (1.P)** were added at the user's request.
- **Deployment on any OS:** Windows runs as a service (`manthan-server service run`) with owner-only ACLs; Linux uses systemd. ADR-0017 records the one place with `unsafe` (`crates/manthan-os/src/windows/`).
- **Public repository:** https://github.com/tech-manthan/manthan, so CI runs free on all three OSes. The history was rewritten before publication (no-reply email, no local paths); a backup bundle of the old history is kept outside the repo.
- **CI macOS runner:** GitHub's arm64 macOS runners repeatedly had no capacity on 2026-12-24, so CI runs macOS on the Intel runner (`macos-15-intel`). arm64 macOS is covered by `just check` on this Mac.

## Not covered, known limits

- On Windows: the sidecar manager integration tests (they use a `/bin/sh` fake), symlink tests (need a privilege) and the umask test do not run.
- Throughput is fixed at about 20–25 tokens/s total on this Mac: concurrent users share it.
- Open request rows: 10 and 31 (Phase 0 leftovers, decisions for the user).

## Decisions for the user

1. ~~Approve Phase 1, or name what to change.~~ Approved 2026-12-24.
2. ~~Acknowledge the `manthan-os` row added to `docs/specs/interfaces.md` (the OS-glue crate from 1.P).~~ Acknowledged 2026-12-24.
3. Request row 10: sign-up `409 email_taken` reveals whether an account exists (option A keeps it for Phase 1).
