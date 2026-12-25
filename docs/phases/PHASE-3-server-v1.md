# Phase 3 — Manthan Server v1 (all logins, teams, GPUs, cluster, public launch)

**Goal:** Manthan Server becomes a real multi-user platform: every login method, organisations and roles, plans and quotas, high-throughput GPU engines, cluster deployment with Docker/Kubernetes, a web chat page for end users, and everything needed before opening sign-up to the public.

**Entry criteria:** Phase 1 done. (Can run in parallel with Phase 2.)
**Read first:** ARCHITECTURE-PLAN §1.3–1.6, §7.2 (rows marked for the server), §8, §12.
**Detail level:** workstreams and outcomes are fixed here; the coordinator expands each into task checklists at the start of the phase (same format as Phase 1) and gets user approval.

---

![PHASE-3-server-v1 diagram 1](img/PHASE-3-server-v1-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    K["3.0 Contract step<br/>orgs/teams schema · identity-provider trait · cluster state traits"] --> A & B & C & D & E & F & G
    A["3.A Login methods"]
    B["3.B Orgs, RBAC, plans, quotas"]
    C["3.C GPU engines + smarter routing"]
    D["3.D Cluster mode: Postgres + Valkey"]
    E["3.E Packaging: Docker, Compose, Helm"]
    F["3.F Web chat UI"]
    G["3.G Extra APIs: embeddings, vision, audio"]
    A & B & C & D & E & F & G --> L["3.L Public-launch readiness"]
    L --> V["3.V Verification"]
```

</details>

### 3.A Login methods — owns `crates/manthan-auth` (extends)
- Passkeys/WebAuthn (`webauthn-rs`), TOTP 2FA + recovery codes, magic link / email OTP.
- Social: Google, GitHub, Microsoft, Apple, GitLab (via `openidconnect`/`oauth2`).
- Enterprise: any OIDC provider (Keycloak, Zitadel, Authentik, Entra), SAML 2.0 (`samael`), LDAP/AD (`ldap3`). JIT provisioning, group → role mapping.
- Account linking (same email across methods, with verification), each method on/off by flag.
- Passkey re-registration flow after a `public_url` domain change (§12.1).

### 3.B Orgs, RBAC, plans, quotas — owns `crates/manthan-auth` (authz module), `crates/manthan-router` (quota module)
- Organisations, teams, memberships; roles owner/admin/member/viewer; per-key scopes.
- Plans with quotas: models allowed, RPM, tokens/day and /month, max context, concurrent streams; per-org budgets and alerts.
- SCIM 2.0 user/group provisioning endpoint.
- Usage dashboards (per user/team/model) in the admin UI.

### 3.C GPU engines + smarter routing — owns `crates/manthan-backends`, `crates/manthan-router`
- vLLM and SGLang backends (sidecar or remote), worker registration + heartbeats.
- Tool-call normalisation for open models (Hermes/Qwen/Llama/Mistral formats → OpenAI `tool_calls`), JSON-schema constrained output.
- Prefix/KV-cache-aware routing, admission by free KV blocks, multi-LoRA models, aliases + fallback chains (§8.2–8.3).
- `/v1/responses` (stateful) and `/v1/messages` (Anthropic-compatible) endpoints.

### 3.D Cluster mode — owns `crates/manthan-db`, rate-limit + flag change-feed backends
- Postgres as primary DB; Valkey/Redis for rate limits, sessions cache, flag change pub/sub.
- Stateless gateway (any replica serves any request); leader election for background jobs.
- Backups + restore runbook.

### 3.E Packaging — owns `deploy/`
- Multi-arch Docker images (CPU, CUDA, ROCm variants for workers), signed with cosign, SBOM.
- `docker compose` stack: manthan-server + vLLM + Postgres + Valkey + Caddy.
- Helm chart: gateway Deployment + HPA, GPU worker StatefulSets, KEDA scaler on queue depth, CloudNativePG, cert-manager, external-dns, Prometheus/Grafana dashboards.
- Cloudflare Tunnel option completed.

### 3.F Web chat UI — owns `web/chat`
- ChatGPT-style page for end users: conversations, model picker (only allowed models), streaming, markdown/code rendering, file/image attach (with 3.G), conversation history, share links (flag), settings, API key page.
- Same React + Vite stack as the web console (ADR-0019, which replaced Svelte); embedded in the binary; behind `features.web_chat_ui`.
- White-labelled with the server theme, like the console. Design on the canvas (section 18) and get the user's approval before building.
- Added at the user's request (2026-12-25), to match ChatGPT/Claude. Each item below is behind its own flag, and admins choose per plan:
  - **Projects:** folders of chats with shared files and custom instructions.
  - **Chat management:** search across chats, pin, rename, archive, delete, export.
  - **Edit and regenerate**, with answer branches ("2/3") and a stop button.
  - **Custom instructions / system prompt** per user and per project.
  - **Artifacts panel:** code and documents in a side panel, with versions.
  - **Tools in chat:** web search (provider from config), run code (sandboxed), MCP connectors. Reuses the agent's tool system and permission rules.
  - **Memory:** a user-controlled on/off switch and a list the user can view and delete. The default is an open question for the user.
  - **Voice input** (with the whisper.cpp sidecar from 3.G).
  - **Slash commands** in the composer.
  - **Quota/token meter** in the chat.
  - **Admin:** per-plan chat features (tools, upload size, memory, sharing), conversation retention, and prompt-logging status shown read-only (off by default).
- User decisions (2026-12-25):
  - Conversations are stored in the server database (SQLite single-node, Postgres in cluster mode), with migrations.
  - Memory is off by default.
  - Web search must be free: pluggable `web_search.provider`. The default is a self-hosted SearXNG run as a separate service over HTTP (AGPL-3.0, not linked into Manthan). API providers can be added by config. A built-in "fetch page" tool reads a URL (respecting robots.txt, size limits, no private-network addresses). No web search runs unless an admin turns it on.
  - Run code is in the first release (sandboxed).
  - Share links: both kinds, inside the org and public, each behind its own flag.
  - Voice input: both, transcribed on the server (whisper.cpp, 3.G) or in the browser, chosen by an admin setting.
  - Prompt logging: when an admin turns it on, users see a clear notice in the chat.
  - Retention: conversations are kept until the user deletes them. An admin setting (`chat.retention`, default off) can auto-delete them after N days. Approved 2026-12-25.

### 3.G Extra APIs — owns `crates/manthan-gateway` (new routes), `crates/manthan-backends`
- Embeddings + rerank endpoints, vision input on chat, audio transcription (whisper.cpp sidecar), Files API (upload once, reference by id).

### 3.H Manthan client libraries — owns `sdk/clients/`
- Added at the user's request (2026-12-25): our own client libraries, like OpenAI's `openai` and Anthropic's `anthropic` packages. **Python** and **TypeScript** first, then **Rust** (reusing the CLI's client code).
- Generated from the server's OpenAPI description (`docs/specs/api.md` / the OpenAPI list), with a thin hand-written layer on top. A CI check fails when the libraries drift from the API.
- Chat, completions, embeddings and models use the same call shapes as the OpenAI library, so switching is easy. Manthan-only parts: API keys, usage and quotas, admin (people, invites, waitlist, plans), feature flags, model catalog, public info. Later: chat history, projects and files (3.F/3.G). The Phase 4 Agent SDK (4.H) becomes part of the same packages (`manthan.agent`).
- Streaming, retries with backoff, typed errors that match the server's error codes, and timeouts. No telemetry.
- Tests run against a real server with a tiny model, like the Phase 1 OpenAI SDK suites.
- Docs: a "Client libraries" section in the docs site with examples in each language.
- **Publishing to PyPI, npm and crates.io needs the user's approval.** Check package-name availability first.

### 3.L Public-launch readiness — coordinator + user
- Terms of use, privacy policy (what is stored, retention, prompt logging off by default), acceptable-use policy — **drafted for the user's review, not published without approval**.
- Abuse controls: CAPTCHA on, sign-up rate limits, per-plan caps, report/ban tools, content moderation hook (optional classifier model).
- Status page + uptime alerts; incident runbook.
- Model licence review for every model served.
- Pen-test style pass against the threat model (reviewer agent).

## Exit criteria
1. Each login method works end to end (automated tests + one manual run each).
2. Two orgs isolated from each other (tests); quotas enforced per plan.
3. On a GPU machine (cloud rental is fine): vLLM backend serves ≥50 concurrent streams within the agreed latency targets; load-test report.
4. `docker compose up` and `helm install` both bring up a working stack from published images.
5. Web chat UI usable by an invited user, including projects, search, edit/regenerate, artifacts, uploads and the per-plan admin controls. Tools, memory and voice are each tested on and off.
6. Manthan client libraries (3.H): Python and TypeScript pass their suites against a real server, and the drift check is green in CI.
7. Launch checklist (3.L) complete and approved by the user before `auth.signup.mode = open` on any public deployment.
