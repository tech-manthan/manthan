# Phase 0 — Foundation

**Goal:** everything needed so that several agents can build Phase 1 in parallel without colliding: a working repo and toolchain, CI, written contracts (DB schema, API, flags, config, errors), architecture decisions, a threat model, and the local model environment on the Mac. **No product features in this phase.**

**Entry criteria:** `ARCHITECTURE-PLAN.md` exists (it does). User decisions in §12 of the plan.
**Read first:** ARCHITECTURE-PLAN §0, §1, §4, §8.2, §9, §11, §12.
**Duration guide:** 1–3 days of agent time.

---

## Fixed decisions for this phase (write each as an ADR in 0.F)

| # | Decision | Choice |
|---|---|---|
| ADR-0001 | Language | Rust (stable, edition 2024) for all server, agent, CLI code |
| ADR-0002 | Repo shape | One monorepo at `~/manthan-apps`, one Cargo workspace |
| ADR-0003 | HTTP stack | `tokio` + `axum` + `tower`/`tower-http`; `reqwest` for upstream HTTP |
| ADR-0004 | Inference on the Mac | **llama.cpp `llama-server` as a managed sidecar process** (not in-process bindings): crash isolation, multimodal support, OpenAI-compatible API. In-process bindings can be revisited later |
| ADR-0005 | Database | `sqlx` with SQLite now, Postgres-compatible SQL from day one (no SQLite-only features) |
| ADR-0006 | IDs | UUIDv7 for rows; prefixed public IDs (`usr_`, `key_`, `inv_`, `mdl_`...) |
| ADR-0007 | Tokens | Access: EdDSA (Ed25519) JWT, 15 min. Refresh: opaque, rotating, server-side, revocable. API keys: `mk_live_<random>` stored as SHA-256 hash with a prefix for lookup |
| ADR-0008 | Passwords | Argon2id (`argon2` crate), OWASP parameters |
| ADR-0009 | Config | Layered with `figment`: defaults → `manthan.toml` → `MANTHAN_*` env → CLI flags |
| ADR-0010 | Feature flags | Own registry + evaluator crate implementing the OpenFeature provider interface (ARCHITECTURE-PLAN §12.3) |
| ADR-0011 | API docs | OpenAPI 3.1 generated from code with `utoipa`; the hand-written spec in 0.C is the contract it must match |
| ADR-0012 | Errors | OpenAI-compatible error body `{ "error": { "message", "type", "code", "param" } }` on `/v1/*`; same shape on admin routes |
| ADR-0013 | Admin web UI | Svelte 5 + Vite SPA in `web/admin`, built to static files and embedded in the binary with `rust-embed` |
| ADR-0014 | Exposure | Tailscale Funnel by default, provider switchable in config (§12.1) |
| ADR-0015 | Licenses | Only permissive dependencies (MIT/Apache-2.0/BSD/ISC/Zlib/MPL-2.0); enforced by `cargo deny` |
| ADR-0016 | Observability | `tracing` + OpenTelemetry; Prometheus `/metrics` |

Crate versions: use the latest stable release of each crate at the time of writing the workspace. Check crates.io/docs.rs rather than relying on memory.

---

## Workstreams

![PHASE-0-foundation diagram 1](img/PHASE-0-foundation-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    A["0.A Repo + workspace skeleton"] --> B["0.B CI + quality gates"]
    A --> C["0.C Specs: DB · API · flags · config · errors"]
    A --> F["0.F ADRs + docs structure"]
    A --> G["0.G Agent workflow files"]
    C --> D["0.D Threat model"]
    E["0.E Mac model environment"] --> X
    B & C & D & F & G --> X["0.X Review gate<br/>user approves specs"]
    X --> P1["Phase 1 can start"]
```

</details>

0.A runs first (an hour). Then 0.B, 0.C, 0.E, 0.F, 0.G run in parallel; 0.D starts once the 0.C drafts exist.

### 0.A Repo and workspace skeleton — owner: coordinator
Owns: repo root files, `Cargo.toml`, `crates/*/Cargo.toml`, `crates/*/src/lib.rs` stubs.
- [x] `git init`; `.gitignore` (target, `.env*`, `*.gguf`, `models/`, `data/`, `node_modules`, `.DS_Store`); `.gitattributes`. (`c67db29`)
- [x] Move nothing that exists: keep `ARCHITECTURE-PLAN.md` and `diagrams/` at the root. (`c67db29`)
- [x] `rust-toolchain.toml` (stable, components rustfmt + clippy), `rustfmt.toml`, workspace lints in `Cargo.toml` (`unsafe_code = "forbid"` by default, clippy pedantic as warn). (`c67db29`)
- [x] Workspace members as empty library crates with a `//!` header saying their purpose: (`c67db29`)

```
crates/
  manthan-config      layered config loading + validation
  manthan-flags       flag registry, evaluator, targeting, OpenFeature provider
  manthan-protocol    shared wire types: OpenAI/Anthropic request/response, errors, IDs
  manthan-db          sqlx pool, migrations, repositories
  manthan-telemetry   tracing, metrics, audit-log writer
  manthan-auth        passwords, sessions, tokens, API keys, invites, sign-up
  manthan-backends    Backend trait, llama-server sidecar manager, mock backend
  manthan-router      model registry, aliases, queues, scheduling, routing
  manthan-gateway     axum routes, middleware, SSE streaming
  manthan-server      the `manthan-server` binary: serve, migrate, admin, flags, doctor
web/admin             Svelte admin UI (Phase 1)
docs/  adr/ specs/ phases/
scripts/              setup and helper scripts
deploy/               launchd plists, Tailscale/Cloudflare configs (Docker/Helm in Phase 3)
```

- [x] `justfile` with: `just check` (fmt, clippy -D warnings, test, deny), `just test`, `just run`, `just migrate`, `just diagrams`, `just web` (build admin UI). (`c67db29`)
- [x] `cargo build` and `just check` pass on the empty workspace. (`c67db29`)

### 0.B CI and quality gates — owner: agent B
Owns: `.github/`, `deny.toml`, `.pre-commit-config.yaml` (or `lefthook.yml`).
- [x] GitHub Actions workflow: matrix macOS-arm64, Linux-x86_64, Windows-x86_64 → fmt, clippy, test, `cargo deny check`, build. Cache with `Swatinem/rust-cache`. (`97ac493`)
- [x] `deny.toml`: license allow-list from ADR-0015, bans duplicate major versions where practical, advisories on. (`97ac493`)
- [x] Pre-commit hook running fmt + clippy on changed crates. (`97ac493`)
- [x] PR template with the definition-of-done checklist from `docs/phases/README.md`. (`97ac493`)
- [x] Don't push or create a GitHub repo. Leave that to the user (ask). (`97ac493`)

### 0.C Specs (the contracts) — owner: agent C
Owns: `docs/specs/`, `crates/manthan-db/migrations/0001_init.sql`, `crates/manthan-protocol/src/**` (types only).
- [x] `docs/specs/db-schema.md` + `0001_init.sql`. Tables at minimum: `users`, `credentials_password`, `sessions` (refresh tokens), `api_keys`, `invites`, `invite_redemptions`, `waitlist`, `plans`, `models`, `model_aliases`, `flag_overrides`, `flag_rules`, `usage_events`, `audit_log`, `email_tokens` (verify/reset), `device_codes`. Indexes, FKs, timestamps in UTC, soft-delete where needed. Must run on SQLite and Postgres. (`520a2af, 561860e`)
- [x] `docs/specs/api.md`: every Phase 1 endpoint with method, path, auth, request/response JSON, errors, streaming format: (`520a2af, 561860e`)
  - OpenAI-compatible: `POST /v1/chat/completions` (stream + non-stream, tools, `response_format`), `POST /v1/completions`, `POST /v1/embeddings`, `GET /v1/models`.
  - `GET /v1/flags` (client-visible flags for the caller).
  - Auth: `POST /auth/signup`, `/auth/login`, `/auth/logout`, `/auth/refresh`, `/auth/verify-email`, `/auth/password/forgot`, `/auth/password/reset`, device flow `/auth/device/code`, `/auth/device/token`, `/auth/device/approve`.
  - Me: `GET /v1/me`, `GET/POST/DELETE /v1/me/api-keys`.
  - Admin: users, invites, waitlist, models, plans, flags, usage, audit (`/admin/...`).
  - Health: `/healthz`, `/readyz`, `/metrics`.
- [x] `docs/specs/streaming.md`: SSE framing identical to OpenAI (`data: {...}\n\n`, final `data: [DONE]`), keep-alive comments every 15 s while queued, queue-position events (as SSE comments, so OpenAI SDKs ignore them), behaviour on client disconnect. (`520a2af, 561860e`)
- [x] `docs/specs/flags.md`: the full Phase 1 flag catalogue: key, type, default, scopes, client-visible, restart-required, description. Start from ARCHITECTURE-PLAN §12.2–12.3. (`520a2af, 561860e`)
- [x] `docs/specs/config.md`: every `manthan.toml` key with type, default, env var name; secrets list (env/file only). (`520a2af, 561860e`)
- [x] `docs/specs/errors.md`: error codes table (HTTP status, `type`, `code`, when). (`520a2af, 561860e`)
- [x] `manthan-protocol` crate: Rust types for all of the above (serde), with round-trip tests against **real OpenAI-format JSON samples** saved under `crates/manthan-protocol/tests/fixtures/`. (`520a2af, 561860e`)
- [x] Trait signatures (no implementations) agreed in `docs/specs/interfaces.md`: `Backend`, `Mailer`, `FlagSource`, `Clock`, repository traits. These let Phase 1 workstreams mock each other. (`520a2af, 561860e`)

### 0.D Threat model — owner: agent D (starts after 0.C drafts)
Owns: `docs/specs/threat-model.md`.
- [x] Assets, trust boundaries (internet → Tailscale/Cloudflare → gateway → sidecar → disk), attacker types (anonymous internet user, malicious signed-up user, stolen API key, compromised admin session). (`13fd537`)
- [x] STRIDE per boundary; for each threat the mitigation **and the test that proves it** (becomes Phase 1 test cases). Must cover: credential stuffing, sign-up abuse, invite enumeration, token theft/replay, CSRF on cookie routes, SSRF via any URL input, prompt-log privacy, resource exhaustion (huge prompts, many streams, max_tokens), path traversal in model loading, sidecar port exposure (bind 127.0.0.1 only), admin UI XSS, secrets in logs. (`13fd537`)

### 0.E Mac model environment — owner: agent E
Owns: `scripts/setup-mac.sh`, `docs/specs/test-models.md`, `deploy/macos/`.
- [x] `scripts/setup-mac.sh`: installs (via Homebrew) `llama.cpp`, `just`, `sqlx-cli`, `oha` (load testing), `node`; checks Rust toolchain; idempotent; prints versions. (`6426d84, af78353`)
- [x] **Pick and document test models for the 16 GB M4** (research current options; don't rely on memory). Need three, all permissively licensed, GGUF available: (`6426d84, af78353`)
  1. Main chat/coding model, ~4–8B, Q4_K_M (≈3–5 GB), with reliable tool calling.
  2. Small vision model with an mmproj file (on demand).
  3. Embedding model.
  Plus a **tiny model (≤1B) for CI/integration tests**.
- [x] Script to download them into `models/` (ignored by git) with SHA-256 verification. (`6426d84, af78353`)
- [x] Measure on this Mac: load time, tokens/s single stream, tokens/s with `--parallel 4`, memory used. Record in `docs/specs/test-models.md`. (`6426d84, af78353`)
- [x] Confirm `llama-server` flags we'll rely on: `--port`, `--host 127.0.0.1`, `--parallel`, `--ctx-size`, `--jinja` (tool-call templates), `--mmproj`, `--metrics`, `--cache-type-k/v`, `/health`, `/v1/chat/completions` streaming, `/tokenize`. (`6426d84, af78353`)

### 0.F ADRs and docs structure — owner: agent F
Owns: `docs/adr/`, `docs/README.md`.
- [x] One file per decision in the table above (`docs/adr/0001-rust.md` ...), format: Context / Decision / Consequences / Alternatives. (`a98bfa3`)
- [x] `docs/README.md`: map of the docs. (`a98bfa3`)

### 0.G Agent workflow files — owner: coordinator
Owns: `CLAUDE.md`, `AGENTS.md`, `CONTRIBUTING.md`, `docs/phases/requests.md`.
- [x] `CLAUDE.md` exists (written at planning time); update with final commands once 0.A is done. `AGENTS.md` = same content (or a one-line pointer) for non-Claude agents. (`bef47e8`)
- [x] `CONTRIBUTING.md`: branch naming, commit style (Conventional Commits), worktree workflow, definition of done. (`bef47e8`)
- [x] `docs/phases/requests.md`: empty template for cross-workstream change requests. (`bef47e8`)

### 0.X Review gate — owner: coordinator + **user**
- [x] Reviewer agent checks specs for consistency (API ↔ DB ↔ flags ↔ protocol types ↔ threat model). (review 2026-12-19; fixes `561860e`, `c6f4709`, `b6e64b9`)
- [ ] Present to the user a one-page summary: the endpoints, the tables, the flags, the chosen test models and measured speed, and the open questions. **The user approves before Phase 1 starts.**

---

## Exit criteria
1. `just check` is green on macOS; CI workflow file is valid (`actionlint` passes).
2. `docs/specs/` contains db-schema, api, streaming, flags, config, errors, interfaces, threat-model, test-models; `0001_init.sql` applies cleanly to SQLite **and** Postgres (`sqlx migrate run` against both; Postgres via a local container or `postgres` from Homebrew).
3. `manthan-protocol` fixture round-trip tests pass.
4. `llama-server` serves the chosen main model on the Mac and a raw `curl` streaming request works; numbers recorded.
5. 16 ADRs written.
6. User approved the specs (record the date in `docs/phases/reports/PHASE-0-report.md`).
