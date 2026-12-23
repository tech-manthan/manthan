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
- [x] `manthan.toml` loading via figment: defaults → file → `MANTHAN_*` env → CLI; validation with clear errors naming the key and file; unknown keys rejected. (`a26b0ee`)
- [x] `public_url` derivations (§12.1): OAuth redirect base, email link base, CORS origins, cookie `Secure` attribute (cookies are host-only: no `Domain` attribute). (`a26b0ee`)
- [x] Flag registry: typed declarations (bool, enum, int, duration, string, list, json), defaults, scopes, `client_visible`, `restart_required`. Declared with a macro or builder; catalogue matches `docs/specs/flags.md` (test enforces it). (`f9bd558`)
- [x] Evaluation layers: default → file `[flags]` → env `MANTHAN_FLAG_*` → DB override → targeting rules (user, role, plan, % rollout with stable hashing). (`b4e7d80`)
- [x] `explain(key, context)` returns the value **and** which layer/rule decided it. (`b4e7d80`)
- [x] Hot reload: DB override change → in-process `tokio::sync::watch` broadcast; file change → reload via file watcher. Evaluation is lock-free on the hot path (`arc-swap`). (`b4e7d80`)
- [x] OpenFeature provider implementation (`open-feature` crate) over the evaluator. (`b4e7d80`)
- [x] Tests: layer precedence, targeting, % rollout stability, invalid values rejected, hot reload. (`a26b0ee`, `f9bd558`, `b4e7d80`)

### 1.B Database layer — owns `crates/manthan-db`
- [x] sqlx pool, migrations embedded (`sqlx::migrate!`), `manthan-server migrate` uses them. (`1001c53`)
- [x] Repositories implementing the repository traits: users, credentials, sessions, api_keys, invites, waitlist, plans, models, flag overrides/rules, usage events, audit log, email tokens, device codes. (`6c4e17b`)
- [x] Usage events written in batches (buffered channel, flush every 1 s or N events) so the request path never waits on the DB. (`864d169`)
- [x] Tests run against SQLite in-memory; a `postgres` test job (feature `pg-tests`) runs the same tests against Postgres. (`6c4e17b`)

### 1.C Auth + accounts — owns `crates/manthan-auth`
- [x] Password sign-up/login (Argon2id), password reset, email verification tokens (hashed, single use, expiring). (`0551bff`)
- [x] Sign-up modes from flags: `open` / `approval` / `invite_only` / `closed` (§12.2). Email-domain allow/deny lists. Per-IP sign-up limits. CAPTCHA hook interface (implementation: Cloudflare Turnstile verifier, off by default). (`71680f9`, `0551bff`)
- [x] Invites: create (role, plan, uses, expiry, optional email lock), list, revoke, redeem; who-can-invite and per-user caps from flags. Constant-time token comparison; invite codes ≥128 bits of randomness. (`0551bff`)
- [ ] Tokens: EdDSA JWT access tokens (15 min), opaque rotating refresh tokens with reuse detection (reuse revokes the whole family). Browser: refresh token in an HttpOnly, Secure, SameSite=Strict cookie scoped to `Path=/auth` (ADR-0007), access token held in memory, plus a CSRF token for state-changing cookie routes. API clients: `Authorization: Bearer`. Issuing, rotation, reuse detection and the CSRF value are done in `71680f9`, `0551bff`; the cookie and the CSRF check are set by 1.F.
- [x] API keys: `mk_live_…` shown once, stored hashed, scopes, expiry, last-used timestamp, revoke. (`0551bff`)
- [x] Device authorization flow (RFC 8628) for the CLI: `device/code` → user approves in browser → `device/token`. (`0551bff`, `698524a`, `a4af92f`)
- [ ] Roles: `admin`, `member`; first user created via `manthan-server admin create-user --admin` (no web bootstrap). Roles and `Accounts::create_user` are done in `0551bff`; the subcommand is 1.F.
- [x] `Mailer` implementations: `log` (dev: prints the link), `smtp` (lettre). Choice in config. **Ask the user before sending to real addresses.** (`065b65a`)
- [x] Brute-force protection: per-account and per-IP login throttling with backoff. (`71680f9`, `0551bff`)
- [x] Tests for every threat-model item that belongs to auth. (`71680f9`, `065b65a`, `0a7b435`, `28acd4d`, `a170acb`, `0d281b8`, `01544aa`, `83f4ae8`, `698524a`, `a4af92f`, `2686f00`, `f74c2d0`)

### 1.D Backends + llama-server sidecar — owns `crates/manthan-backends`
- [x] `Backend` trait impls: `LlamaServerBackend` (HTTP to a sidecar), `OpenAiCompatBackend` (any remote OpenAI-format URL, e.g. later vLLM), `MockBackend` (deterministic tokens, configurable latency/errors). (`dabf40f`)
- [x] Sidecar manager: spawns `llama-server` per model with flags from config (`--host 127.0.0.1`, random free port, `--parallel`, `--ctx-size`, `--jinja`, `--mmproj` when set, `--metrics`), waits for `/health`, restarts on crash with backoff, captures logs into tracing. (`1747fbd`)
- [x] Load modes per model: `always` and `on_demand` (load on first request, unload after `idle_unload`); LRU eviction when the memory budget (flag `models.memory_budget_mb`, default 9 GB on this Mac) would be exceeded. While loading, queued requests get keep-alives. (`1bd1a20`)
- [x] Streaming: parse upstream SSE → typed chunks → re-emit. Tool calls passed through in OpenAI shape. Cancellation: dropping the stream aborts the upstream request. (`dabf40f`)
- [x] Capacity reporting: slots busy/free from llama-server `/slots` or `/metrics` → used by the router. (`dabf40f`)
- [x] Tokenize endpoint passthrough (for token counting). (`dabf40f`)
- [x] Integration test with the tiny CI model (skipped if the model file is absent, with a clear message). (`4dd9c65`)

### 1.E Router + queues — owns `crates/manthan-router`
- [x] Model registry from config + DB: ids, aliases (`manthan-fast` …), enabled flag, allowed plans, max context. (`c052e96`)
- [x] Per-model bounded queue; priority classes (interactive > agent > batch, from key scope or header); weighted fair share across users. (`c052e96`)
- [x] Admission: per-key/per-user concurrent-stream limits, RPM and tokens/day from the user's plan (token bucket; in-memory store behind a trait so Valkey can replace it in Phase 3). (`26b8312`, `c052e96`)
- [x] Queue full or limits hit → typed error → 429 with `Retry-After`. (`671a335`, `c052e96`)
- [x] Queue position + wait time exposed to the gateway (for keep-alive comments and metrics). (`c052e96`)
- [x] Cancellation propagates: client gone → remove from queue or abort in-flight. (`c052e96`)
- [x] Property tests: fairness (one heavy user can't starve others), no lost requests, limits exact. (`26b8312`, `c052e96`)

### 1.F Gateway — owns `crates/manthan-gateway`, `crates/manthan-server`
- [x] All routes from `docs/specs/api.md`, request validation, OpenAI-compatible errors, request-ID header, body size limits, timeouts, CORS from config, security headers. (`2e846fb`, `095d662`, `8cf377d`, `699176c`, `c7eb4c5`, `debb306`)
- [x] SSE: correct headers, no compression on streams, keep-alive comment every 15 s, `[DONE]`, disconnect detection. (`095d662`, `c7eb4c5`)
- [x] OpenAPI generated with utoipa at `/openapi.json`; CI test diffs it against `docs/specs/api.md` endpoints. (`c7eb4c5`; route list only, no schemas: request 72)
- [x] `/healthz` (process up), `/readyz` (DB ok + at least one model ready or loadable), `/metrics`. (`2e846fb`, `b0b081e`)
- [x] Serves the embedded admin UI at `{ui.base_path}` (default `/ui`; `/admin/*` is the JSON API — see `docs/specs/api.md`, ADR-0013). (`c7eb4c5`, `40d37ce`, `5c19c7f`)
- [x] `manthan-server` binary subcommands: `serve`, `migrate`, `admin create-user|invite|reset-password`, `flags list|get|set|explain`, `doctor`, `version`. (`b0b081e`, `9fd2827`; `doctor` covers 1.F's checks, 1.I extends it)
- [x] Graceful shutdown: stop accepting, drain streams (bounded), stop sidecars. (`c7eb4c5`, `b0b081e`)

### 1.G Telemetry + audit — owns `crates/manthan-telemetry`
- [x] tracing setup (JSON logs in prod, pretty in dev), OTLP exporter optional by config. (`269cb87`, `435b296`)
- [x] Prometheus metrics: requests, TTFT, inter-token latency, tokens in/out, queue depth and wait, active streams, sidecar state, 429 counts, by model. (`e85c011`)
- [x] Audit log writer: admin actions, flag changes (old → new), invites, key creation/revocation, logins (success/fail). (`e85c011`)
- [x] Redaction layer: never log passwords, tokens, API keys, prompt bodies (unless `privacy.log_prompts` flag is on). (`269cb87`)

### 1.H Admin web UI — owns `web/admin`
- [x] Svelte 5 + Vite + TypeScript; API client generated from `/openapi.json`. (`0e2e6fd`, `59cc0ed`: hand-written typed client from api.md for now, as briefed; `npm run gen:api` generates types from a downloaded `/openapi.json`, not part of the build)
- [x] Pages: login, dashboard (models up, active streams, queue, today's tokens), users (list, role, plan, disable), invites (create with role/plan/uses/expiry, copy link, revoke), waitlist (approve/deny), API keys (own), models (status, load/unload, enable/disable), flags (value, **source layer**, edit override, rules, history), audit log. (`32fb2f0`, `84a4909`; also signup, verify-email, reset-password, device and account with own invites. After review: plans, model creation and aliases, usage, and user creation and deletion `baaa342`, `768a3e7`; CAPTCHA on sign-up, waitlist and login `22313df`)
- [x] `just web` builds into the path `rust-embed` reads; CI builds it. (`0e2e6fd`, `8b8ed9f`: `web/admin/dist`; serving contract for 1.F in requests.md #70)
- [x] Accessible, keyboard-navigable; no external CDNs (works offline). (`84a4909`: labels, skip link, focus moved to `main` on navigation, visible focus; `npm run lint` and the dist check refuse external URLs)
- npm licence report (`npm run licenses`, 2026-12-23, dev and runtime): 96 packages, MIT 76, MPL-2.0 12 (`lightningcss`, used by Vite), Apache-2.0 5, BSD-2-Clause 1, BSD-3-Clause 1, ISC 1: all allowed. `happy-dom` is used for tests instead of `jsdom`, whose `lru-cache` is BlueOak-1.0.0 (not on the list). Nothing from npm ends up in the bundle except the Svelte runtime (MIT).

### 1.I CLI, doctor, exposure, launchd — owns `deploy/`, `scripts/`, `docs/ops/`
- [x] `manthan-server doctor`: config valid, DB reachable, `llama-server` found + version, model files present and checksums OK, memory budget fits, port free, `public_url` resolves, TLS valid, SSE streams end to end **through the public URL**.
- [x] Tailscale Funnel: `scripts/expose-tailscale.sh` (checks `tailscale` installed + logged in, enables Funnel to `127.0.0.1:<port>`, prints the URL and the `public_url` to set). **Ask the user before enabling public exposure.** Dry run unless `--yes-expose-publicly`; PowerShell twin for Windows. (`88ab0e0`, `7770e21`, `fb0d967`, `6e3362d`, `dd83047`)
- [x] Cloudflare Tunnel alternative documented and scripted (`scripts/expose-cloudflare.sh`), unused by default. (`0eade63`, `7770e21`, `95a3bec`, `6e3362d`)
- [x] launchd plists for `manthan-server` (and `caffeinate` behaviour) in `deploy/macos/`, install/uninstall script. Also `deploy/linux/` (systemd) and `deploy/windows/` (Task Scheduler), each with a dry run. (`3cd3802`, `8358f3e`, `7770e21`, `5cbdba6`)
- [x] `docs/ops/mac-hosting.md`: step-by-step for the user, including keep-awake settings (§9.4). Written as `docs/ops/hosting.md` + `macos.md`, `linux.md`, `windows.md` (deployment is OS-independent; request 80). (`95a3bec`, `1ae879f`, `2778186`)

### 1.J Test suites + load test — owns `tests/` (workspace-level), `loadtest/`
- [x] End-to-end tests (spawn server with MockBackend): sign-up modes, invite redemption, login/refresh/logout, API key auth, device flow, limits → 429, flag override changes behaviour live, admin authz (member can't call admin routes). (`93ddd5a`: crate `tests/e2e`, 31 tests; admin authz iterates the OpenAPI route table checked against api.md; request row 89)
- [x] **OpenAI SDK compatibility**: Python `openai` and Node `openai` packages, streaming and non-streaming, tool calls, against the real server + tiny model. (`3cec83b`: `just sdk-setup`, `just sdk-test`; Python openai 3.76.1 9/9, Node openai 7.82.1 7/7, embeddings included)
- [x] Threat-model tests from `docs/specs/threat-model.md`. (`93ddd5a`: the 1.J tests named there, plus `every_threat_model_test_exists`; seven 1.I doctor tests still missing, request row 90)
- [x] Load test (`oha` or `k6`) with scenarios: 1 → 8 → 16 concurrent streams on the main model; mixed two models with on-demand loading; client disconnects mid-stream; queue overflow. (`3cec83b`: `loadtest/loadtest.py` + `oha`, `just loadtest <scenario>`)
- [x] Results in `docs/phases/reports/PHASE-1-loadtest.md` (TTFT p50/p95, tokens/s per stream, total tokens/s, memory, 429 counts). (`2fca980`)

### 1.K Model catalog — owns `crates/manthan-catalog`; extends `manthan-gateway` (catalog routes), `manthan-server` (CLI), `manthan-db` (migration 0003, `DownloadRepo`), `manthan-config` (`[catalog]`), `manthan-flags` (4 flags)
User decision 2026-12-23: browse and search Hugging Face GGUF models and install one in one step, plus import from the local Ollama store. Engine stays `llama-server`; Ollama's registry is never used.
- [x] Spec: api.md § Model catalog (rows 80–88), config.md `[catalog]`, flags.md `models.catalog.*`/`models.ollama.import_enabled`, db-schema.md `model_downloads`, interfaces.md § Model catalog, errors.md codes, threat-model.md T-CAT-01…07. (7589e24, c3f7e89)
- [x] Migration 0003 + `DownloadRepo` (SQLite and Postgres). (df9d1b5; pg-tests green)
- [x] Hugging Face client: search, repo files (variants, shards, mmproj, licence, gated, fits), curated list. (ca36c00)
- [x] Downloader: pinned sha, partial files + Range resume, SHA-256 + GGUF magic, atomic rename, redirect allow-list, token only to the base origin, size and disk checks, cancel, restart recovery. (ca36c00, 1ebc9b4)
- [x] Registration through the `POST /admin/models` validation, licence recorded in audit and `settings.origin`, optional load. (7bce2e8)
- [x] Ollama store: list, import by hard link or copy, digest and magic checks, never writes the store. (ca36c00, 1ebc9b4)
- [x] Admin routes 80–88 and CLI `manthan-server models search|files|install|downloads|import-ollama|ollama-list` (plus `curated`). (7bce2e8, d6ff070)
- [x] Tests with a local mock Hugging Face server; threat tests T-CAT-01…07. (1ebc9b4, 7bce2e8)
- [x] One real tiny download (≤ 100 MB) into a scratch `models_dir`: `ggml-org/tiny-llamas` `stories15M-q4_0.gguf` (19,077,344 bytes, sha256 `6151b192…1a04` at `99dd1a73`) downloaded in 33 s, verified, registered, loaded by llama-server and answered a completion; files deleted afterwards.
- [x] UI page `/admin/catalog`: curated list, search, repo variants (licence, gated, memory estimate, fits), install with explicit licence acceptance, downloads with progress (polled only while active and visible) and cancel, Ollama list and import; flags that are off are named. (779f182, ced784c)
- [x] Review fixes H1, M1–M4, L1–L10 (0e07be6 … 72deed4; request rows 85, 86).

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
