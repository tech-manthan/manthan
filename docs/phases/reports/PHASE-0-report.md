# Phase 0 report: Foundation

**Status:** all workstreams merged to `main`; **approved 2026-12-19** (user delegated approval to the coordinator: "you check and approve them").
**Date:** 2026-12-19. **User approval:** 2026-12-19, delegated to the coordinator. A red-team pass was requested at the same time; its findings are tracked in `docs/phases/reports/PHASE-0-redteam.md`.

## Workstreams

| WS | What | Merge |
|---|---|---|
| 0.A | git repo, Cargo workspace (10 stub crates), toolchain, lints, `justfile`, baseline `deny.toml` | `c67db29` |
| 0.B | GitHub Actions (macOS/Linux/Windows: fmt, clippy, test, build; cargo-deny; actionlint), `deny.toml`, lefthook pre-commit, PR template | `97ac493` |
| 0.C | Specs (`api`, `streaming`, `errors`, `db-schema`, `flags`, `config`, `interfaces`), `0001_init.sql`, `manthan-protocol` types + fixtures | `520a2af`, review fixes `561860e` |
| 0.D | Threat model: 79 threats (20 High / 40 Med / 19 Low), each with a mitigation and a named Phase 1 test | `13fd537` |
| 0.E | `setup-mac.sh`, pinned model downloader (SHA-256), benchmark script, `test-models.md`, launchd template | `6426d84`, `af78353` |
| 0.F | 16 ADRs + index, `docs/README.md` | `a98bfa3` |
| 0.G | `CLAUDE.md` update, `AGENTS.md`, `CONTRIBUTING.md`, `requests.md` template | `bef47e8` |
| 0.X | Reviewer agent: "Ready with fixes" → 4 blocking + 17 should-fix items, all applied | `561860e`, `c6f4709`, `b6e64b9` |

All commits are authored by the user's git identity with no AI attribution (checked: `git log --format=%B | grep -ciE "co-authored|generated with"` → `0`).

## Exit criteria (evidence from `main`, 2026-12-19)

| # | Criterion | Result | Evidence |
|---|---|---|---|
| 1 | `just check` green on macOS; CI file valid | ✅ | `just check` exit 0 (fmt, clippy `-D warnings`, tests, `cargo deny`: "advisories ok, bans ok, licenses ok, sources ok"); `actionlint` → no findings. CI not yet run on GitHub (no remote). |
| 2 | Specs present; `0001_init.sql` applies to SQLite **and** Postgres | ✅ | `docs/specs/`: api, config, db-schema, errors, flags, interfaces, streaming, test-models, threat-model, README. `sqlx migrate run` → "Applied 1/migrate init" on SQLite (16 tables) and on a throwaway Postgres 16.15 cluster on 127.0.0.1 (16 tables); cluster deleted afterwards. |
| 3 | `manthan-protocol` fixture round-trip tests pass | ✅ | `cargo test -p manthan-protocol`: 10 unit + 13 fixture tests passed (38 JSON fixtures: 18 verbatim from OpenAI's OpenAPI spec, 10 constructed, 10 Manthan). |
| 4 | `llama-server` serves the main model; raw `curl` stream works; numbers recorded | ✅ | Qwen3.5-4B Q4_K_M on `127.0.0.1` (lsof), healthy in ~4 s, 401 without key, streamed 11 SSE events ending `data: [DONE]`. Numbers in `docs/specs/test-models.md` §4. |
| 5 | 16 ADRs written | ✅ | `ls docs/adr/0*.md \| wc -l` → 16 |
| 6 | User approved the specs | ✅ | 2026-12-19, delegated to the coordinator (decisions below). |

## Contract summary

- **Endpoints: 78** — 6 health/meta/UI, 5 OpenAI-compatible (`/v1/chat/completions`, `/v1/completions`, `/v1/embeddings`, `/v1/models`, `/v1/models/{model}`), 1 flags, 7 me/API keys/invites, 15 auth (incl. device flow), 44 admin.
- **Tables: 16** — users, credentials_password, sessions, api_keys, invites, invite_redemptions, waitlist, plans, models, model_aliases, flag_overrides, flag_rules, usage_events, audit_log, email_tokens, device_codes. Portable SQL: UUIDv7 as TEXT, BIGINT epoch-ms times, JSON as TEXT, CHECK enums, partial unique indexes.
- **Flags: 76 fixed + 5 per model.** `auth.signup.mode` default `invite_only`; `auth.invites.who_can_invite` default `admins`.
- **Errors: 64 codes**, OpenAI error body; RFC 8628 format only on `/auth/device/code` and `/auth/device/token`.
- **Interfaces:** Backend, Router, Auth, TokenService, PasswordHasher, Mailer, FlagSource, Clock, AttemptLimiter, RateLimitStore, repositories, audit/usage sinks; fakes for each.

## Test models (16 GB M4 Air, llama.cpp build 11146)

| Role | Model | Size | Gen tok/s (1 stream) | 4 concurrent total |
|---|---|---|---|---|
| Main (chat/code/tools) | Qwen3.5-4B Q4_K_M | 2.74 GB | 27.9 | ~29 (≈7 per stream) |
| Vision | same + mmproj-F16 | +0.67 GB | 27.4 | — |
| Embedding | Qwen3-Embedding-0.6B Q8_0 | 0.64 GB | ~1,690 tok/s embedded | — |
| Tiny (CI) | Qwen3.5-0.8B Q4_K_M | 0.53 GB | ~95 | ~123 |
| Optional "smart" | Qwen3.5-9B Q4_K_M | 5.68 GB | 14.5–17 | ~16 |

All Apache-2.0. Main model passed 8/8 tool-call checks. Throughput does **not** grow with `--parallel` on this GPU (flat ~30 tok/s total for 1–8 sequences).

## Provisional decisions taken during review (confirm or change)

1. Cookies: `Secure` unless http on loopback; `serve`/`doctor` refuse an http `public_url` on a non-loopback host.
2. Sidecar runs with `--fit off` and every fit-affected argument explicit; API key via env `LLAMA_API_KEY`; environment cleared with an allow-list.
3. Malformed tool-call JSON from the model is passed through unchanged (OpenAI behaviour).
4. Admin UI at `ui.base_path` (default `/ui`); `/admin/*` is the JSON API.
5. `/metrics` on a separate loopback listener (admin-only on the main one); `/openapi.json` needs a login unless `api.openapi.public`.
6. Main model Qwen3.5-4B (9B opt-in).

## Open decisions for the user

1. **GAP-09** — sign-up returns `409 email_taken` (reveals that an account exists; rate-limited) **or** a "check your email" flow.
2. **GAP-28** — run the server and sidecars under a dedicated macOS service account before public exposure, **or** accept same-user risk while testing.
3. Default plan limits: free 10 req/min · 50k tokens/day; member 30 · 300k; admin 120 · 2M.
4. Concurrency on this Mac: default `--parallel 2` and plan for 2–3 concurrent users (not 4)?
5. Thinking off by default for agent turns?
6. `deny.toml`: keep duplicate major versions as an error (may need `skip` entries in Phase 1) or downgrade to a warning; allow `CDLA-Permissive-2.0` / `BSL-1.0` when needed (ADR-0015 update).
7. Update `ARCHITECTURE-PLAN.md` where ADRs override it (`fk_live_` → `mk_live_`, monorepo layout, in-process llama bindings)?
8. GitHub: create a remote and push (outward-facing — only on your go-ahead); run CI on `ws/**` pushes too?

## Known gaps / follow-ups into Phase 1

- CI has never run on GitHub (no remote).
- Phase 1.0 must add workspace deps for the interfaces: `async-trait`, `futures`, `tokio`, `tokio-util`, `url`, `reqwest`.
- sqlx compile-time query checking against both SQLite and Postgres needs a strategy (per-backend repos vs `sqlx::Any`).
- Confirm which forwarded-client-IP header Tailscale Funnel sends (GAP-03, Phase 1.I).
- npm dependencies of `web/admin` need their own licence/advisory check (cargo-deny doesn't cover them).
- The reserved llama-server flag list must be re-checked whenever the pinned llama.cpp build changes.

## Decisions taken on approval (2026-12-19, coordinator, delegated by the user)

1. GAP-09: keep `409 email_taken` (option A). Sign-up is `invite_only` by default and per-IP limited; revisit before `auth.signup.mode = open`.
2. GAP-28: same-user risk accepted while the server is private; a dedicated macOS service account is **required before enabling public exposure** (Phase 1.I gate).
3. Default plan limits accepted as seeded.
4. Default `--parallel 2`; plan for 2–3 concurrent users on this Mac.
5. Thinking off by default for agent turns (flag-controlled).
6. Duplicate major versions stay denied (add `skip` entries with reasons); `CDLA-Permissive-2.0` and `BSL-1.0` allowed when first needed, via an ADR-0015 amendment.
7. `ARCHITECTURE-PLAN.md`: ADRs win; a pointer note is added at the top of the plan.
8. GitHub remote/push: **not done** — outward-facing, needs the user's explicit go-ahead. CI runs on `main` pushes and PRs only.
