# Phase 1 — Manthan Server MVP

**Goal:** Manthan Server runs natively on the MacBook Air M4 (16 GB) and is reachable by anyone over a free Tailscale Funnel URL. Invited people (and, when the flag allows, open sign-ups) create accounts, get API keys, and use the **official OpenAI SDKs unchanged** to stream answers from local open-weight models. Several users at once are queued fairly, limits are enforced, and every setting is a runtime feature flag.

**Entry criteria:** Phase 0 exit criteria met and specs approved by the user.
**Read first:** ARCHITECTURE-PLAN §1, §8, §9, §12; all of `docs/specs/`.
**Out of scope (later phases):** passkeys, TOTP, OAuth/OIDC/SAML/LDAP, orgs/teams, vLLM/SGLang, Postgres cluster mode, Docker/Helm, web chat UI, Files/Batch APIs, server-side tools.

---

## Workstreams

![PHASE-1-server-mvp diagram 1](img/PHASE-1-server-mvp-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    K["1.0 Contract step<br/>coordinator"] --> A & B & C & D & E & G
    A["1.A Config + flags"]
    B["1.B Database layer"]
    C["1.C Auth + accounts"]
    D["1.D Backends + llama-server sidecar"]
    E["1.E Router + queues"]
    G["1.G Telemetry + audit"]
    A & B & C & D & E & G --> F["1.F Gateway (HTTP API)"]
    F --> H["1.H Admin web UI"]
    F --> I["1.I CLI, doctor, exposure, launchd"]
    F --> J["1.J Test suites + load test"]
    H & I & J --> V["1.V Verification + report"]
```

</details>

All workstreams after 1.0 start at the same time against the traits from `docs/specs/interfaces.md`, using mocks. 1.F wires real implementations together as they land; 1.H/1.I/1.J start against the API spec and a mock server, and finish against the real one.

### 1.0 Contract step — coordinator
- [x] Implement the traits from `docs/specs/interfaces.md` as code (no logic) in their crates, plus in-memory fakes in a `testing` module behind a `test-util` Cargo feature.
- [x] `AppState` struct shape in `manthan-gateway` (what each handler can reach).
- [x] Merge to `main`; then start all workstreams.

### 1.A Config + feature flags — owns `crates/manthan-config`, `crates/manthan-flags`
- [x] `manthan.toml` loading via figment: defaults → file → `MANTHAN_*` env → CLI; validation with clear errors naming the key and file; unknown keys rejected. (`aa0459c`)
- [x] `public_url` derivations (§12.1): OAuth redirect base, email link base, CORS origins, cookie `Secure` attribute (cookies are host-only: no `Domain` attribute). (`aa0459c`)
- [x] Flag registry: typed declarations (bool, enum, int, duration, string, list, json), defaults, scopes, `client_visible`, `restart_required`. Declared with a macro or builder; catalogue matches `docs/specs/flags.md` (test enforces it). (`b3f66f4`)
- [x] Evaluation layers: default → file `[flags]` → env `MANTHAN_FLAG_*` → DB override → targeting rules (user, role, plan, % rollout with stable hashing). (`6120076`)
- [x] `explain(key, context)` returns the value **and** which layer/rule decided it. (`6120076`)
- [x] Hot reload: DB override change → in-process `tokio::sync::watch` broadcast; file change → reload via file watcher. Evaluation is lock-free on the hot path (`arc-swap`). (`6120076`)
- [x] OpenFeature provider implementation (`open-feature` crate) over the evaluator. (`6120076`)
- [x] Tests: layer precedence, targeting, % rollout stability, invalid values rejected, hot reload. (`aa0459c`, `b3f66f4`, `6120076`)

### 1.B Database layer — owns `crates/manthan-db`
- [x] sqlx pool, migrations embedded (`sqlx::migrate!`), `manthan-server migrate` uses them. (`87d3434`)
- [x] Repositories implementing the repository traits: users, credentials, sessions, api_keys, invites, waitlist, plans, models, flag overrides/rules, usage events, audit log, email tokens, device codes. (`7ce8227`)
- [x] Usage events written in batches (buffered channel, flush every 1 s or N events) so the request path never waits on the DB. (`5a545d0`)
- [x] Tests run against SQLite in-memory; a `postgres` test job (feature `pg-tests`) runs the same tests against Postgres. (`7ce8227`)

### 1.C Auth + accounts — owns `crates/manthan-auth`
- [x] Password sign-up/login (Argon2id), password reset, email verification tokens (hashed, single use, expiring). (`c84d7c9`)
- [x] Sign-up modes from flags: `open` / `approval` / `invite_only` / `closed` (§12.2). Email-domain allow/deny lists. Per-IP sign-up limits. CAPTCHA hook interface (implementation: Cloudflare Turnstile verifier, off by default). (`e558ad3`, `c84d7c9`)
- [x] Invites: create (role, plan, uses, expiry, optional email lock), list, revoke, redeem; who-can-invite and per-user caps from flags. Constant-time token comparison; invite codes ≥128 bits of randomness. (`c84d7c9`)
- [ ] Tokens: EdDSA JWT access tokens (15 min), opaque rotating refresh tokens with reuse detection (reuse revokes the whole family). Browser: refresh token in an HttpOnly, Secure, SameSite=Strict cookie scoped to `Path=/auth` (ADR-0007), access token held in memory, plus a CSRF token for state-changing cookie routes. API clients: `Authorization: Bearer`. Issuing, rotation, reuse detection and the CSRF value are done in `e558ad3`, `c84d7c9`; the cookie and the CSRF check are set by 1.F.
- [x] API keys: `mk_live_…` shown once, stored hashed, scopes, expiry, last-used timestamp, revoke. (`c84d7c9`)
- [x] Device authorization flow (RFC 8628) for the CLI: `device/code` → user approves in browser → `device/token`. (`c84d7c9`, `45ceb17`, `1c8832c`)
- [ ] Roles: `admin`, `member`; first user created via `manthan-server admin create-user --admin` (no web bootstrap). Roles and `Accounts::create_user` are done in `c84d7c9`; the subcommand is 1.F.
- [x] `Mailer` implementations: `log` (dev: prints the link), `smtp` (lettre). Choice in config. **Ask the user before sending to real addresses.** (`7b76938`)
- [x] Brute-force protection: per-account and per-IP login throttling with backoff. (`e558ad3`, `c84d7c9`)
- [x] Tests for every threat-model item that belongs to auth. (`e558ad3`, `7b76938`, `844c775`, `e4f9ee3`, `0a9aa2c`, `375855e`, `d9a6dc6`, `4dd04b4`, `45ceb17`, `1c8832c`, `d1fd7f5`, `d16cb47`)

### 1.D Backends + llama-server sidecar — owns `crates/manthan-backends`
- [x] `Backend` trait impls: `LlamaServerBackend` (HTTP to a sidecar), `OpenAiCompatBackend` (any remote OpenAI-format URL, e.g. later vLLM), `MockBackend` (deterministic tokens, configurable latency/errors). (`bae716b`)
- [x] Sidecar manager: spawns `llama-server` per model with flags from config (`--host 127.0.0.1`, random free port, `--parallel`, `--ctx-size`, `--jinja`, `--mmproj` when set, `--metrics`), waits for `/health`, restarts on crash with backoff, captures logs into tracing. (`d907d6b`)
- [x] Load modes per model: `always` and `on_demand` (load on first request, unload after `idle_unload`); LRU eviction when the memory budget (flag `models.memory_budget_mb`, default 9 GB on this Mac) would be exceeded. While loading, queued requests get keep-alives. (`ea0ee85`)
- [x] Streaming: parse upstream SSE → typed chunks → re-emit. Tool calls passed through in OpenAI shape. Cancellation: dropping the stream aborts the upstream request. (`bae716b`)
- [x] Capacity reporting: slots busy/free from llama-server `/slots` or `/metrics` → used by the router. (`bae716b`)
- [x] Tokenize endpoint passthrough (for token counting). (`bae716b`)
- [x] Integration test with the tiny CI model (skipped if the model file is absent, with a clear message). (`5c24b3b`)

### 1.E Router + queues — owns `crates/manthan-router`
- [x] Model registry from config + DB: ids, aliases (`manthan-fast` …), enabled flag, allowed plans, max context. (`f64317c`)
- [x] Per-model bounded queue; priority classes (interactive > agent > batch, from key scope or header); weighted fair share across users. (`f64317c`)
- [x] Admission: per-key/per-user concurrent-stream limits, RPM and tokens/day from the user's plan (token bucket; in-memory store behind a trait so Valkey can replace it in Phase 3). (`9495b73`, `f64317c`)
- [x] Queue full or limits hit → typed error → 429 with `Retry-After`. (`2274241`, `f64317c`)
- [x] Queue position + wait time exposed to the gateway (for keep-alive comments and metrics). (`f64317c`)
- [x] Cancellation propagates: client gone → remove from queue or abort in-flight. (`f64317c`)
- [x] Property tests: fairness (one heavy user can't starve others), no lost requests, limits exact. (`9495b73`, `f64317c`)

### 1.F Gateway — owns `crates/manthan-gateway`, `crates/manthan-server`
- [x] All routes from `docs/specs/api.md`, request validation, OpenAI-compatible errors, request-ID header, body size limits, timeouts, CORS from config, security headers. (`dd30443`, `38e34d3`, `e8488d5`, `8a5dba4`, `f6096e7`, `1e3219f`)
- [x] SSE: correct headers, no compression on streams, keep-alive comment every 15 s, `[DONE]`, disconnect detection. (`38e34d3`, `f6096e7`)
- [x] OpenAPI generated with utoipa at `/openapi.json`; CI test diffs it against `docs/specs/api.md` endpoints. (`f6096e7`; route list only, no schemas: request 72)
- [x] `/healthz` (process up), `/readyz` (DB ok + at least one model ready or loadable), `/metrics`. (`dd30443`, `511018b`)
- [x] Serves the embedded admin UI at `{ui.base_path}` (default `/ui`; `/admin/*` is the JSON API — see `docs/specs/api.md`, ADR-0013). (`f6096e7`, `69eb3f2`, `cdc3634`)
- [x] `manthan-server` binary subcommands: `serve`, `migrate`, `admin create-user|invite|reset-password`, `flags list|get|set|explain`, `doctor`, `version`. (`511018b`, `e2082e3`; `doctor` covers 1.F's checks, 1.I extends it)
- [x] Graceful shutdown: stop accepting, drain streams (bounded), stop sidecars. (`f6096e7`, `511018b`)

### 1.G Telemetry + audit — owns `crates/manthan-telemetry`
- [x] tracing setup (JSON logs in prod, pretty in dev), OTLP exporter optional by config. (`413eb6d`, `d8f30c1`)
- [x] Prometheus metrics: requests, TTFT, inter-token latency, tokens in/out, queue depth and wait, active streams, sidecar state, 429 counts, by model. (`40a0fd3`)
- [x] Audit log writer: admin actions, flag changes (old → new), invites, key creation/revocation, logins (success/fail). (`40a0fd3`)
- [x] Redaction layer: never log passwords, tokens, API keys, prompt bodies (unless `privacy.log_prompts` flag is on). (`413eb6d`)

### 1.H Admin web UI — owns `web/admin`
- [x] Svelte 5 + Vite + TypeScript; API client generated from `/openapi.json`. (`baab9c4`, `93475b7`: hand-written typed client from api.md for now, as briefed; `npm run gen:api` generates types from a downloaded `/openapi.json`, not part of the build)
- [x] Pages: login, dashboard (models up, active streams, queue, today's tokens), users (list, role, plan, disable), invites (create with role/plan/uses/expiry, copy link, revoke), waitlist (approve/deny), API keys (own), models (status, load/unload, enable/disable), flags (value, **source layer**, edit override, rules, history), audit log. (`0bc3eaa`, `3a13df8`; also signup, verify-email, reset-password, device and account with own invites. After review: plans, model creation and aliases, usage, and user creation and deletion `b42e49c`, `55d7010`; CAPTCHA on sign-up, waitlist and login `7c15bda`)
- [x] `just web` builds into the path `rust-embed` reads; CI builds it. (`baab9c4`, `6591d3f`: `web/admin/dist`; serving contract for 1.F in requests.md #70)
- [x] Accessible, keyboard-navigable; no external CDNs (works offline). (`3a13df8`: labels, skip link, focus moved to `main` on navigation, visible focus; `npm run lint` and the dist check refuse external URLs)
- npm licence report (`npm run licenses`, 2026-12-23, dev and runtime): 96 packages, MIT 76, MPL-2.0 12 (`lightningcss`, used by Vite), Apache-2.0 5, BSD-2-Clause 1, BSD-3-Clause 1, ISC 1: all allowed. `happy-dom` is used for tests instead of `jsdom`, whose `lru-cache` is BlueOak-1.0.0 (not on the list). Nothing from npm ends up in the bundle except the Svelte runtime (MIT).

### 1.I CLI, doctor, exposure, launchd — owns `deploy/`, `scripts/`, `docs/ops/`
- [x] `manthan-server doctor`: config valid, DB reachable, `llama-server` found + version, model files present and checksums OK, memory budget fits, port free, `public_url` resolves, TLS valid, SSE streams end to end **through the public URL**.
- [x] Tailscale Funnel: `scripts/expose-tailscale.sh` (checks `tailscale` installed + logged in, enables Funnel to `127.0.0.1:<port>`, prints the URL and the `public_url` to set). **Ask the user before enabling public exposure.** Dry run unless `--yes-expose-publicly`; PowerShell twin for Windows. (`679ad4b`, `17858fc`, `2c717a3`, `c6a3970`, `9b10a95`)
- [x] Cloudflare Tunnel alternative documented and scripted (`scripts/expose-cloudflare.sh`), unused by default. (`93a692b`, `17858fc`, `47d7fa5`, `c6a3970`)
- [x] launchd plists for `manthan-server` (and `caffeinate` behaviour) in `deploy/macos/`, install/uninstall script. Also `deploy/linux/` (systemd) and `deploy/windows/` (Task Scheduler), each with a dry run. (`7ba7b71`, `21f2362`, `17858fc`, `cc66b02`)
- [x] `docs/ops/mac-hosting.md`: step-by-step for the user, including keep-awake settings (§9.4). Written as `docs/ops/hosting.md` + `macos.md`, `linux.md`, `windows.md` (deployment is OS-independent; request 80). (`47d7fa5`, `2c67f3e`, `1a3df2d`)

### 1.J Test suites + load test — owns `tests/` (workspace-level), `loadtest/`
- [x] End-to-end tests (spawn server with MockBackend): sign-up modes, invite redemption, login/refresh/logout, API key auth, device flow, limits → 429, flag override changes behaviour live, admin authz (member can't call admin routes). (`9264391`: crate `tests/e2e`, 31 tests; admin authz iterates the OpenAPI route table checked against api.md; request row 89)
- [x] **OpenAI SDK compatibility**: Python `openai` and Node `openai` packages, streaming and non-streaming, tool calls, against the real server + tiny model. (`5feb884`: `just sdk-setup`, `just sdk-test`; Python openai 3.76.1 9/9, Node openai 7.82.1 7/7, embeddings included)
- [x] Threat-model tests from `docs/specs/threat-model.md`. (`9264391`: the 1.J tests named there, plus `every_threat_model_test_exists`; seven 1.I doctor tests still missing, request row 90)
- [x] Load test (`oha` or `k6`) with scenarios: 1 → 8 → 16 concurrent streams on the main model; mixed two models with on-demand loading; client disconnects mid-stream; queue overflow. (`5feb884`: `loadtest/loadtest.py` + `oha`, `just loadtest <scenario>`)
- [x] Results in `docs/phases/reports/PHASE-1-loadtest.md` (TTFT p50/p95, tokens/s per stream, total tokens/s, memory, 429 counts). (`74916f8`)

### 1.K Model catalog — owns `crates/manthan-catalog`; extends `manthan-gateway` (catalog routes), `manthan-server` (CLI), `manthan-db` (migration 0003, `DownloadRepo`), `manthan-config` (`[catalog]`), `manthan-flags` (4 flags)
User decision 2026-12-23: browse and search Hugging Face GGUF models and install one in one step, plus import from the local Ollama store. Engine stays `llama-server`; Ollama's registry is never used.
- [x] Spec: api.md § Model catalog (rows 80–88), config.md `[catalog]`, flags.md `models.catalog.*`/`models.ollama.import_enabled`, db-schema.md `model_downloads`, interfaces.md § Model catalog, errors.md codes, threat-model.md T-CAT-01…07. (56daf7f, 91e7ea5)
- [x] Migration 0003 + `DownloadRepo` (SQLite and Postgres). (ce57dac; pg-tests green)
- [x] Hugging Face client: search, repo files (variants, shards, mmproj, licence, gated, fits), curated list. (2ece9dc)
- [x] Downloader: pinned sha, partial files + Range resume, SHA-256 + GGUF magic, atomic rename, redirect allow-list, token only to the base origin, size and disk checks, cancel, restart recovery. (2ece9dc, 23e2076)
- [x] Registration through the `POST /admin/models` validation, licence recorded in audit and `settings.origin`, optional load. (6c6686c)
- [x] Ollama store: list, import by hard link or copy, digest and magic checks, never writes the store. (2ece9dc, 23e2076)
- [x] Admin routes 80–88 and CLI `manthan-server models search|files|install|downloads|import-ollama|ollama-list` (plus `curated`). (6c6686c, 3d42769)
- [x] Tests with a local mock Hugging Face server; threat tests T-CAT-01…07. (23e2076, 6c6686c)
- [x] One real tiny download (≤ 100 MB) into a scratch `models_dir`: `ggml-org/tiny-llamas` `stories15M-q4_0.gguf` (19,077,344 bytes, sha256 `6151b192…1a04` at `99dd1a73`) downloaded in 33 s, verified, registered, loaded by llama-server and answered a completion; files deleted afterwards.
- [x] UI page `/admin/catalog`: curated list, search, repo variants (licence, gated, memory estimate, fits), install with explicit licence acceptance, downloads with progress (polled only while active and visible) and cancel, Ollama list and import; flags that are off are named. (1f0364d, 211d7dd)
- [x] Review fixes H1, M1–M4, L1–L10 (9587f09 … 4731fb7; request rows 85, 86).

### 1.V Verification — verifier agent
Runs the exit criteria below from a clean checkout and writes `docs/phases/reports/PHASE-1-report.md`.

---

## Exit criteria
1. Fresh clone → `scripts/setup-mac.sh` → `just check` green → `manthan-server migrate` → `manthan-server serve` works with the chosen models.
2. From **another device** over the Tailscale Funnel URL: an invited user signs up, verifies email (log mailer is fine), creates an API key, and the official OpenAI Python SDK streams a chat completion from the local model. Screenshot or log in the report.
3. CLI device login flow works end to end (approve in browser, token issued).
4. 4 concurrent streams succeed on the Mac with fair interleaving; the 5th+ request queues and gets keep-alives; beyond queue capacity → 429 with `Retry-After`.
5. Changing `auth.signup.mode` in the admin UI takes effect **without restart**; `flags explain` shows the source.
6. Two models configured (main + on-demand vision or embed); requests to the second load it, idle unload works, memory stays within budget.
7. Client disconnect frees the slot within 1 s (metric shows it).
8. All threat-model tests pass; no secrets or prompts in logs (grep test).
9. Load-test report written with real numbers.
10. User has seen the demo and approved.
