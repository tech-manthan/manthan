# Phase 3 coordination status

Working notes of the Phase 3 coordinator, so any session can resume. Updated at each merge.

## Start
Phase 2 was approved on 2026-12-25 and the user asked for Phase 3 to start ("if phase 2 done, start the phase 3"). The plan in `PHASE-3-server-v1.md` says the coordinator expands each workstream into a task checklist and gets the user's approval first. This file is that checklist. **Approved by the user on 2026-12-25** ("yeahd do all of them"), together with decisions 1–5 below.

## Rules for every Phase 3 agent
The Phase 1 and Phase 2 rules apply (see `PHASE-1-status.md`, `PHASE-2-status.md`, `CLAUDE.md`), plus:
- Never edit an applied migration file. Add a new numbered migration and its line in `crates/migrations.sha256`. Every new table gets a SQLite and a Postgres migration.
- Every new behaviour sits behind a flag in `crates/manthan-flags/src/catalogue.rs`, off by default unless the checklist says otherwise. Every flag is listed in `docs/flags.md` and the docs site.
- Every feature a user or admin sees gets a page in `docs/site` in the same branch. The user will supply accounts, keys and providers later, so every feature that needs one (social and company logins, email, web search, GPU engines, registries, Cloudflare, Valkey, Postgres) gets a step-by-step **set-up guide** the user can follow alone: what to create at the provider, which values to copy, which flags and settings to set, and how to check it works.
- No plan labels (3.A, request 141, …) in code, comments or user-facing strings.
- The Postgres 18 service on port 5432 is not ours: never touch it. Postgres tests use a throwaway Postgres 16 cluster on a free port, started and stopped by the test script.
- No real third-party traffic in tests: identity providers, web search, GPU engines and registries are faked or run locally.
- Disk is small (about 33 GB free): own target dir per worktree, `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_BUILD_JOBS=8`; delete it at merge.
- Nothing outward-facing without the user: no pushing images or packages, no OAuth app registration, no real email, no publishing the legal pages.

## Plan (at most 4 agents at once)
1. **3.0 contract** → `main` (one agent, then coordinator review).
2. **Wave 1:** 3.B orgs and quotas, 3.A login methods, 3.G extra APIs, 3.H client libraries.
3. **Wave 2:** 3.F web chat (after the user approves the canvas design, section 18), 3.D cluster mode, 3.C GPU engines (code and fakes; the real GPU run comes later).
4. **Wave 3:** 3.E packaging, 3.L launch readiness.
5. Reviewer on each merge; verifier for 3.V; stop at `reports/PHASE-3-report.md` for approval.

## Checklists

### 3.0 Contract
- [ ] Schema for organisations, teams, memberships, roles, plan quotas, identity links (user ↔ provider subject), passkeys, TOTP secrets and recovery codes, conversations, messages, projects, files, share links. SQLite and Postgres migrations, checksums added.
- [ ] Traits in code with in-memory fakes: `IdentityProvider` (OIDC, SAML, LDAP, social), `OrgRepo`, `ConversationRepo`, `FileStore`, `RateLimitStore` and `FlagChangeFeed` (local and Valkey), `LeaderElection`, `WebSearchProvider`.
- [ ] Protocol types and OpenAPI entries for every new route, so 3.H can generate from them.
- [ ] Flags for every item below, all off by default, in the catalogue.
- [ ] Spec `docs/specs/server-v1.md` and an ADR for orgs/tenancy and for the identity-provider design.

### 3.A Login methods (`crates/manthan-auth`)
- [ ] TOTP two-factor with recovery codes; admins can require it per org.
- [ ] Passkeys (WebAuthn): register, sign in, remove; re-register flow after a `public_url` change.
- [ ] Magic link and email one-time code.
- [ ] Social sign-in: Google, GitHub, Microsoft, Apple, GitLab. Each needs its own client id and secret, entered by the admin; tested against a fake provider.
- [ ] Any OIDC provider (Keycloak, Zitadel, Authentik, Entra), tested against a local fake.
- [ ] SAML 2.0 and LDAP/AD, with just-in-time accounts and group → role mapping.
- [ ] Account linking by verified email; each method on/off by flag; admin screens and sign-in page buttons.
- [ ] Docs page for each method, with the provider set-up steps.

### 3.B Orgs, roles, plans, quotas (`manthan-auth` authz, `manthan-router` quotas)
- [ ] Organisations, teams, memberships; roles owner, admin, member, viewer; scopes per API key.
- [ ] Plan quotas: allowed models, requests per minute, tokens per day and month, max context, concurrent streams; org budgets and alerts.
- [ ] Two orgs fully isolated (tests over every route).
- [ ] SCIM 2.0 users and groups.
- [ ] Usage dashboards per user, team and model in the admin UI.

### 3.C GPU engines and routing (`manthan-backends`, `manthan-router`)
- [ ] vLLM and SGLang backends (sidecar or remote), worker registration and heartbeats.
- [ ] Tool-call normalisation for Hermes, Qwen, Llama and Mistral formats; JSON-schema constrained output.
- [ ] Prefix-cache-aware routing, admission by free KV blocks, LoRA adapters, aliases and fallback chains.
- [ ] `/v1/responses` and `/v1/messages` (Anthropic-compatible).
- [ ] Tests against recorded engine responses. The 50-stream load test needs a rented GPU (decision below).

### 3.D Cluster mode (`manthan-db`, rate-limit and flag change-feed backends)
- [ ] Postgres as the main database for every repo (the whole db suite runs on both).
- [ ] Valkey for rate limits, the session cache and flag change pub/sub.
- [ ] Stateless gateway: two replicas behind one URL pass the same tests; leader election for background jobs.
- [ ] Backup and restore runbook, tried once.

### 3.E Packaging (`deploy/`)
- [ ] Multi-arch Docker images (CPU, and CUDA/ROCm worker variants), SBOM, cosign signing set up.
- [ ] `docker compose` stack: server, vLLM, Postgres, Valkey, Caddy. Tried on this Mac with the CPU image and llama.cpp in place of vLLM.
- [ ] Helm chart: gateway with autoscaling, GPU workers, KEDA, CloudNativePG, cert-manager, external-dns, dashboards; checked with `helm lint` and a local kind cluster.
- [ ] Cloudflare Tunnel option.
- [ ] Publishing images to a registry waits for the user.

### 3.F Web chat (`web/chat`), after design approval
- [ ] React + Vite + TanStack app, embedded in the binary, behind `features.web_chat_ui`, themed like the console.
- [ ] Conversations in the database, model picker (allowed models only), streaming, markdown and code, history, settings.
- [ ] Projects, search, pin/rename/archive/delete/export, edit and regenerate with branches, stop.
- [ ] Custom instructions, artifacts panel, slash commands, quota meter.
- [ ] Tools: web search (SearXNG by default, off until an admin turns it on), fetch page, run code in a sandbox, MCP connectors.
- [ ] Memory (off by default), voice input (server or browser), share links (org and public, separate flags).
- [ ] Admin: per-plan chat features, `chat.retention`, prompt-logging notice.
- [ ] Phone and desktop layouts; docs pages.

### 3.G Extra APIs (`manthan-gateway`, `manthan-backends`)
- [ ] Rerank endpoint (embeddings exist already).
- [ ] Image input on chat, for vision models.
- [ ] Audio transcription with a whisper.cpp sidecar.
- [ ] Files API: upload once, use by id.

### 3.H Client libraries (`sdk/clients/`)
- [ ] Python and TypeScript, generated from the OpenAPI description plus a thin hand-written layer; then Rust.
- [ ] OpenAI-shaped chat, completions, embeddings and models; Manthan parts: keys, usage, admin, flags, catalog.
- [ ] Streaming, retries, typed errors, timeouts, no telemetry.
- [ ] Suites against a real server with the tiny model; drift check in CI.
- [ ] Docs section with examples. Check package-name availability; publishing waits for the user.

### 3.L Launch readiness (coordinator and user)
- [ ] Terms, privacy policy and acceptable-use policy, drafted for the user's review (not published).
- [ ] Abuse controls: CAPTCHA, sign-up rate limits, per-plan caps, report and ban tools, optional moderation hook.
- [ ] Status page, uptime alerts, incident runbook.
- [ ] Model licence review for every model served.
- [ ] Security review against the threat model.

## Decisions by the user (2026-12-25)
1. The checklist and order are approved.
2. The chat design (canvas section 18) is approved; 3.F may start in wave 2.
3. GPU test: the user asked whether it can run on this Mac. vLLM and SGLang need an NVIDIA (or AMD) GPU; the Mac's GPU is used through llama.cpp (Metal). So 3.C is built and tested here with recorded engine responses, a scaled-down load test runs here on llama.cpp, and the 50-stream vLLM run waits for an NVIDIA machine or a short cloud rental that the user sets up. The user has a PC with an NVIDIA RTX 3060 (they report 4 GB of video memory; to confirm with `nvidia-smi`). Plan: run vLLM there (Linux or WSL2) as a remote worker over Tailscale, with a small model sized to fit, and do the load test against it. 3.C ships a set-up guide for this.
4. Valkey 9.2.2 installed with Homebrew (not run as a service; tests start their own).
5. Social and company logins, email, web search and registries: built and tested against fakes now; the user registers the real apps later by following the set-up guides.

## Progress
| Step | State |
|---|---|
| Checklist | approved 2026-12-25 |
| 3.0 | merged 2026-12-25 (`d263a58`), live database migrated; requests 141–143 and 146 accepted |
| Wave 1 | started 2026-12-25: 3.B, 3.A, 3.G, 3.H |
| 3.H | merged 2026-12-25 (`a07837c`): Python, TypeScript and Rust clients, live suites 18/18, 13/13, 4/4; requests 180–185 open (183: `MANTHAN_*` env names in the Connect docs stop the server) |
| 3.B | merged 2026-12-25 (`4486325`): orgs, roles, monthly quotas, budgets, SCIM, usage dashboards; live database migrated (0007); requests 160–162 |
| 3.G | merged 2026-12-25: rerank, transcription (whisper.cpp), Files API, image links in chat; live database migrated (0008); requests 170–177 (173: whisper backend kind needs a decision) |
| GPU early run | 2026-12-25: RTX 4090 on RunPod, vLLM, Qwen3-8B through Manthan Server: 50 concurrent, 100 % success, 50 streams 100 % ([evidence](reports/PHASE-3-evidence/gpu-load-test-2026-12-25.md)). Repeat after the GPU-engine work merges |
| 3.A | merged 2026-12-25 (`966baf3`): authenticator apps, passkeys, email link and code, Google, Microsoft, Apple, GitLab, GitHub, any OpenID Connect provider, LDAP/AD, sealed secrets, admin provider editor, set-up guides; no migration needed; every method off by default; requests 150–157 (155: SAML waits for an XML-signature library that passes `cargo deny`) |
| Wave 2 | started 2026-12-25: 3.F web chat, 3.D cluster mode, 3.C GPU engines (migrations 0009, 0010, 0011; requests 190–219) |
| 3.D | merged 2026-12-26: cluster mode (Postgres, Valkey, two replicas, leader lease, S3 files); live database migrated (0010); retention job checked first: nothing older than its windows |
| 3.C | merged 2026-12-26: vLLM and SGLang, self-registering workers, routing, tool-call normalisation, `/v1/responses`, `/v1/messages`; no migration |
| GPU workers run | 2026-12-26: two RTX 4090 pods as workers: 128 at once, 1,865/1,865 succeeded, even split, failover with no failed request ([evidence](reports/PHASE-3-evidence/gpu-workers-2026-12-26.md)) |
| 3.F | merged 2026-12-26 (`ed5b367`): web chat at `/chat`, live database migrated (0009); `features.web_chat_ui` turned on at the user's request |
| 3.L | merged 2026-12-26: terms, privacy and acceptable-use drafts (not published), abuse controls, status and incident runbooks, model licence and security reviews |
| Theme | merged 2026-12-26: one theme cookie and picker for the front page, sign-in, console, chat and docs, saved on the account; live database migrated (0011) |
| 3.E | merged 2026-12-26: images (server, slim, vLLM/SGLang CUDA/ROCm workers), image workflow with SBOM and keyless signing (no push), compose stack tried on this Mac, Helm chart checked with `helm lint` and a kind cluster, Cloudflare Tunnel option; publishing images waits for the user ([compose](reports/PHASE-3-evidence/compose-run.md), [kind](reports/PHASE-3-evidence/helm-kind-run.md)) |
| Fixes | merged 2026-12-26: refused requests counted per minute (migration 0012, flag `usage.rejections.aggregate` on); CLI follow-ups (retries, unreadable streams, sign-in hints, resume meter, redraw 47 ms → 2 ms per frame, one diff, test time limits) |
| Console, smalls, cluster, abuse | merged 2026-12-26: org screens and per-plan web chat settings, Valkey concurrency slots and chat stop across replicas, abuse reports and moderation; live database migrated (0013) |
| Monitoring | merged 2026-12-26: Prometheus, Alertmanager and Grafana for one server, the chart's alert rules; setting it up on this Mac is deferred (below) |
| Database copy | merged 2026-12-27: `manthan-server db copy` moves a SQLite database into PostgreSQL and checks every row; the live server moved to PostgreSQL 16 the same night (its own instance on port 5433, a login service, 3,672 rows in 43 tables copied and checked; the SQLite file is kept for rolling back) |
| Chat tools | merged 2026-12-27: run code in a sandbox and MCP connectors in the web chat, both off by default; live database migrated (0014) |
| Open requests | merged 2026-12-28: every open request row closed (Done or Accepted, none left Open). Built: sign-in, sign-up, CAPTCHA, readiness, build and restart metrics with alerts; worker network allow-list and wrong-token counts; `server.internal_hosts`; a doctor check for plain-HTTP workers; the built-in status page (off); self-service data export and account deletion (off); a console warning for providers that trust email; `fetch_page` range tests; web chat page tests (80 → 208), and an answer being written now survives leaving the chat page; searches skip key files; the server ignores the client libraries' variables. Checked on SQLite and PostgreSQL; no migration |
| 3.V | report written 2026-12-29: [`reports/PHASE-3-report.md`](reports/PHASE-3-report.md), checks in [`verification-final.md`](reports/PHASE-3-evidence/verification-final.md) (54 items: 51 done, 1 partly done (SAML), 2 wait for the user); waits for the user's approval |

## Pending until the end of the whole work (the user, 2026-12-27)
The user decided to do these at the end of all the work, not in Phase 3. They do not block the Phase 3 report.
- [ ] Turn on Cloudflare Turnstile on the live server: the widget is created in Cloudflare; the user saves its secret key to the file the config names, then the coordinator adds the `[auth.turnstile]` section and `captcha = "turnstile"` back (a copy of that config is kept outside the repository), restarts and checks sign-up. Guide: `admin/sign-in.md`.
- [ ] Publish the Docker images to Docker Hub: the user creates the repositories, an access token and the GitHub variables and secret; then a version tag runs the image workflow.
- [ ] Set up monitoring and alerts on this Mac (`deploy/monitoring/`): needs the address for alert emails and an SMTP password file from the user.
- [ ] Decide on SAML sign-in. Advice given: not needed now; it waits for an XML-signature library that passes `cargo deny` (request 155).
- [ ] Decide whether to publish the Python, TypeScript and Rust client libraries (PyPI, npm, crates.io), and under which names.
- [x] A model in Docker on this Mac: the user allowed it for testing (2026-12-27). Qwen3 4B Thinking ran with llama.cpp from the `manthan-server:local` image, CPU only (about 21 tokens a second, 4.4 GB), as an `openai_compat` model; chat, streaming and tool calls passed through Manthan Server. Native Metal stays the default for serving (request 266).

## Known problems to fix
- Done 2026-12-26: the CLI round (21 defects fixed with pty end-to-end tests, audit in `reports/PHASE-3-evidence/cli-audit.md`), the server's `<think>` split, `/readyz` with worker-only models, the `reasoning` capability, the console Workers page.
- Done 2026-12-26: refused requests are counted per minute instead of one usage row each; the CLI audit follow-ups.

