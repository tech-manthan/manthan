# Architecture Plan: Self-Hosted LLM Server + Agentic Code Editor Suite

Date: 2026-12-18. Product family **Manthan** (मंथन, "churning": the deep process that brings out what's valuable): **Manthan Server** (Part 1), **Manthan Agent**, **Manthan Editor**, CLI `manthan` (Part 2).

> **Build plan:** see [`docs/phases/README.md`](docs/phases/README.md) (Phases 0–7, multi-agent rules). Where a phase document or ADR is more specific, it wins. Notably, Phase 0 (ADR-0004) runs llama.cpp as a **managed `llama-server` sidecar process** rather than embedding it in-process. ADRs in [`docs/adr/`](docs/adr/) override this plan where they differ, e.g. API keys are `mk_live_…` (ADR-0007, not `fk_live_`) and the workspace is a flat `crates/` layout (ADR-0002).

---

## 0. The one idea that holds it together

You are building three things. They share code and protocols:

![01-system-overview](diagrams/01-system-overview.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    subgraph P1["PART 1 · Manthan Server"]
        GW["Gateway<br/>auth · quotas · routing<br/>OpenAI + Anthropic compatible API"]
        subgraph WK["Inference workers"]
            EMB["llama.cpp / mistral.rs<br/>embedded: CPU, Metal, small GPU"]
            GPU["vLLM / SGLang<br/>GPU sidecars"]
        end
        GW --> EMB
        GW --> GPU
    end

    subgraph P2["PART 2 · Manthan Agent Core · headless Rust"]
        CORE["Agent loop · tools · permissions · sandbox<br/>MCP · skills · hooks · subagents<br/>memory · sessions · checkpoints"]
        RPC["App-server<br/>JSON-RPC"]
        ACP["ACP adapter"]
        MCPS["MCP server mode"]
        CORE --- RPC
        CORE --- ACP
        CORE --- MCPS
    end

    CORE -- "HTTPS + SSE<br/>/v1/chat/completions · /v1/messages" --> GW
    CORE -. "optional" .-> CLOUD["Frontier APIs<br/>Claude · GPT · Gemini"]

    ED["Manthan Editor<br/>Rust + GPUI, rscode fork"] --> RPC
    CLI["Manthan CLI / TUI<br/>ratatui"] --> RPC
    VSC["VS Code extension<br/>thin TypeScript"] --> RPC
    CI["CI / headless<br/>manthan exec --json"] --> RPC
    JB["JetBrains · Zed · Neovim · Emacs"] --> ACP
    OTHER["Other agents"] --> MCPS
```

</details>

**Rule:** the agent is written once, as a headless engine. Every surface (editor, CLI, extension) is a thin client that speaks a protocol to it. OpenAI's Codex works this way: one Rust harness behind a bidirectional JSON-RPC "App Server" that every Codex surface talks to. Claude Code works the same way through its Agent SDK. If you build the agent separately inside each surface, you end up maintaining 4 agents.

---

## PART 1 — Manthan Server (self-hosted LLM platform)

### 1.1 Language and runtime choices

| Layer | Choice | Why |
|---|---|---|
| Gateway / control plane | **Rust** (tokio + axum + tower; hyper for streaming) | Fast, memory-safe, one static binary for Win/macOS/Linux, no GC pauses during token streaming |
| Embedded inference (desktop, CPU, Apple Metal, small GPU) | **llama.cpp** via `llama-cpp-2` crate, or **mistral.rs** (pure Rust) | Runs everywhere, GGUF quantization, OpenAI-style server built in |
| Data-center GPU inference | **vLLM** (default) or **SGLang** (prefix-heavy, agentic workloads) as sidecar workers | Continuous batching, paged KV cache. Throughput scales with concurrency; llama.cpp's stays flat |
| Desktop wrapper | **Tauri 2** tray app around the same binary | Native installer (.msi/.dmg/.deb/AppImage), small footprint |
| DB | **SQLite** (single node) → **Postgres** (cluster), through `sqlx` | Same schema, switched by config |
| Cache / rate-limit state | In-memory (single node) → **Redis/Valkey** (cluster) | Distributed token buckets |

Don't write your own inference engine. Wrap the best engines behind a `Backend` trait. That's where your differentiation comes from, not from the kernels.

### 1.2 Components

```
manthan-server (single binary, subcommands: serve | worker | admin | migrate)
├── gateway/        HTTP API, SSE/WebSocket streaming, request validation, CORS, size limits
├── auth/           identity, sessions, API keys, OIDC/SAML/LDAP federation, RBAC
├── policy/         quotas (RPM, TPM, concurrent), budgets, per-model access, content filters
├── router/         model registry, load balancing, prefix/KV-cache-aware routing, fallback
├── queue/          priority queue + backpressure (429 + Retry-After), fair scheduling per tenant
├── backends/       trait Backend { chat, embed, tokenize, health }:
│                   llamacpp (in-proc) | mistralrs (in-proc) | vllm | sglang | ollama | openai-compat remote
├── models/         download from HuggingFace, checksum verify, GGUF/safetensors, hot load/unload
├── admin-ui/       web dashboard (users, keys, models, usage, logs); SPA served from the binary
├── observability/  OpenTelemetry traces, Prometheus /metrics, structured JSON logs, audit log
└── config/         layered config + hot reload
```

**Request path through the server:**

![02-server-request-path](diagrams/02-server-request-path.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart LR
    C["Client<br/>app · SDK · agent"] --> TLS["TLS termination<br/>Caddy / Ingress"]
    TLS --> API["gateway<br/>validate · CORS · size limits"]
    API --> AUTH{"auth<br/>JWT / API key"}
    AUTH -- "invalid" --> R401["401 / 403"]
    AUTH -- "ok" --> POL{"policy<br/>RPM · TPM · budget"}
    POL -- "over limit" --> R429["429 + Retry-After"]
    POL -- "ok" --> Q["queue<br/>priority + fair share"]
    Q --> RT["router<br/>model → KV-cache affinity → least load"]
    RT --> B1["llamacpp / mistralrs"]
    RT --> B2["vllm / sglang"]
    RT --> B3["remote OpenAI-compatible"]
    B1 & B2 & B3 -- "token stream SSE" --> C
    API -.-> OBS["observability<br/>OTel · Prometheus · audit log"]
    AUTH -.-> DB[("SQLite / Postgres")]
    POL -.-> RD[("in-memory / Valkey")]
```

</details>

**APIs to expose (compatibility gets you adoption):**
- `POST /v1/chat/completions`, `/v1/completions`, `/v1/embeddings`, `/v1/models` (OpenAI-compatible, so every existing SDK and tool works)
- `POST /v1/messages` (Anthropic-compatible, for tool-use-heavy agents)
- `/v1/responses`-style stateful endpoint (optional, later)
- Tool/function calling + JSON-schema structured output (grammar-constrained decoding on llama.cpp/vLLM)
- `/admin/*` management API, `/healthz`, `/readyz`, `/metrics`

### 1.3 Authentication ("all types of login")

Use a **two-mode design**: built-in auth for solo/small installs, federation for organisations.

| Method | Implementation (Rust crates) |
|---|---|
| Email + password | `argon2` (Argon2id), breach-list check optional |
| Passkeys / WebAuthn | `webauthn-rs` |
| TOTP 2FA + recovery codes | `totp-rs` |
| Magic link / email OTP | `lettre` SMTP |
| Social: Google, GitHub, Microsoft, Apple, GitLab, Discord | `openidconnect` / `oauth2` crates |
| Enterprise SSO: any OIDC IdP, SAML 2.0 | `openidconnect`; `samael` for SAML |
| LDAP / Active Directory | `ldap3` |
| API keys (for apps hitting the LLM) | prefixed random keys (`fk_live_…`), stored as hash, scoped + expiring |
| CLI / headless login | **OAuth 2.0 Device Authorization Grant** (like `gh auth login`) |
| Service-to-service | mTLS or client-credentials grant |

![03-auth-flow](diagrams/03-auth-flow.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart LR
    subgraph IN["Login methods"]
        PW["Password + TOTP"]
        PK["Passkey / WebAuthn"]
        ML["Magic link / email OTP"]
        SO["Google · GitHub · Microsoft · Apple"]
        EN["Enterprise OIDC / SAML<br/>Keycloak · Zitadel · Authentik · Entra"]
        LD["LDAP / AD"]
        DF["Device code flow<br/>CLI · editor"]
    end
    IN --> ID["Manthan identity<br/>users · orgs · teams"]
    ID --> TOK["Access JWT 5–15 min<br/>+ rotating refresh token"]
    ID --> KEY["API keys<br/>hashed · scoped · expiring"]
    TOK & KEY --> RBAC{"RBAC + scopes<br/>owner · admin · member · viewer"}
    RBAC --> LLM["/v1/* model access"]
    RBAC --> ADM["/admin/* management"]
```

</details>

- Sessions: short-lived **EdDSA-signed JWT access tokens** (5–15 min) + rotating refresh tokens stored server-side (revocable).
- Authorization: **RBAC** (owner/admin/member/viewer) + per-key scopes (`models:llama-70b`, `embeddings`, `admin:read`) + org/team multi-tenancy.
- If an org wants a dedicated IdP: plug in **Keycloak** (most complete), **Zitadel** (multi-tenant B2B), **Authentik** (easiest self-host, also protects non-OIDC apps), or **Ory Hydra/Kratos** (API-first, bring your own UI). Manthan acts as an OIDC *relying party*, so any of them works without code changes.

### 1.4 Configuration (one file, every environment)

`manthan.toml` → overridden by `MANTHAN_*` env vars → overridden by CLI flags. Hot-reload on SIGHUP or file watch. Secrets come from env, files, Vault, or Kubernetes Secrets, never from the TOML.

```toml
[server]
bind = "0.0.0.0:8080"
public_url = "https://llm.example.com"

[tls]
mode = "acme"                     # off | file | acme (Let's Encrypt via rustls-acme)

[database]
url = "sqlite://manthan.db"         # or postgres://...

[cache]
url = ""                          # empty = in-memory; redis://... for cluster

[auth]
providers = ["password", "passkey", "google", "github", "oidc:corp"]

[[models]]
id = "qwen-coder-32b"
backend = "llamacpp"
path = "models/qwen.gguf"
ctx = 32768
gpu_layers = "auto"

[[models]]
id = "llama-70b"
backend = "vllm"
url = "http://vllm:8000"
replicas = 2

[limits.default]
rpm = 60
tpm = 100000
concurrent = 4
```

### 1.5 Deployment and scaling ladder

| Tier | How | Internet exposure |
|---|---|---|
| 1. Laptop / desktop | Tauri installer or `manthan serve` | **Cloudflare Tunnel** or **Tailscale Funnel**: no port-forwarding, works behind NAT/CGNAT |
| 2. Single server | `docker compose` (manthan + vllm + postgres + caddy) | **Caddy** or **Traefik** for automatic HTTPS on your domain |
| 3. Cluster | **Helm chart** on Kubernetes: gateway Deployment (stateless, HPA on CPU/RPS), worker StatefulSets on GPU node pools (NVIDIA GPU Operator), **KEDA** autoscaling on queue depth, Postgres (CloudNativePG), Valkey | Ingress-NGINX / Gateway API + cert-manager + external-dns |
| 4. Multi-region | Global LB → regional gateways; model weights on object storage + local NVMe cache | — |

**Tier 3 (Kubernetes) layout:**

![04-kubernetes-deployment](diagrams/04-kubernetes-deployment.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    U["Users / apps / agents"] --> DNS["DNS: llm.example.com<br/>external-dns"]
    DNS --> ING["Ingress / Gateway API<br/>cert-manager TLS"]
    subgraph K8S["Kubernetes cluster"]
        ING --> G1["gateway pod"]
        ING --> G2["gateway pod"]
        ING --> G3["gateway pod · HPA"]
        subgraph GPUPOOL["GPU node pool · NVIDIA GPU Operator"]
            W1["vLLM worker · model A"]
            W2["vLLM worker · model A"]
            W3["SGLang worker · model B"]
        end
        G1 & G2 & G3 --> W1 & W2 & W3
        KEDA["KEDA<br/>scale on queue depth"] -.-> GPUPOOL
        G1 & G2 & G3 --> PG[("Postgres<br/>CloudNativePG")]
        G1 & G2 & G3 --> VK[("Valkey<br/>rate limits · sessions")]
        W1 & W2 & W3 --> S3[("Object storage<br/>model weights + NVMe cache")]
        PROM["Prometheus + Grafana + OTel"] -.-> K8S
    end
```

</details>

**Tier 1 (home machine behind NAT):**

![05-home-tunnel](diagrams/05-home-tunnel.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart LR
    I["Internet users"] --> CF["Cloudflare edge / Tailscale Funnel<br/>your domain + TLS"]
    CF <-- "outbound tunnel, no port forwarding" --> T["cloudflared / tailscaled"]
    subgraph PC["Your PC · Windows / macOS / Linux"]
        T --> F["manthan serve<br/>Tauri tray app"]
        F --> L["llama.cpp · local GPU/CPU"]
        F --> D[("SQLite")]
    end
```

</details>

Scaling rules:
- The gateway is **stateless**, so scale it horizontally. Workers register themselves (heartbeat) with the router.
- Route by model → by **prefix/KV-cache affinity** (same conversation goes to the same worker; this matters a lot for agents that resend long contexts) → by least queue depth.
- Backpressure: bounded queues, return 429 with `Retry-After` instead of letting latency go unbounded.
- Build multi-arch images (amd64/arm64) with CUDA, ROCm, and CPU variants.

### 1.6 Security checklist
TLS everywhere, HSTS, strict CORS, request/body size limits, per-IP + per-key rate limits, prompt/response logging **off by default** (privacy), audit log of admin actions, signed releases (cosign), SBOM, model-file checksum verification, no telemetry.

---

## PART 2 — Manthan Editor + Agent + Extensions + CLI

### 2.1 What rscode actually is (and how to use it)

[rokartur/rscode](https://github.com/rokartur/rscode) (Apache-2.0, ~13k stars, active as of today) is **VS Code 1.151.0 with Electron/DOM/TypeScript replaced by one native Rust process drawing with GPUI** (Zed's UI framework, using a "retained mode" fork). Key design points:

- **Extensions run unchanged** in VS Code's own extension host, as a **Bun** child process per window, talking upstream's RPC protocol over a socket. This is how it gets VS Code extension compatibility without Electron.
- Cargo workspace: `app` (workbench/editor/terminal, the only crate using GPUI), `exthost`, `config`, `files`, `search` (ripgrep), `storage` (SQLite), `textmate`, `treesitter` (wasm), `diff`, `ghostty_vt` (terminal).
- Strict invariants: the UI thread never waits on a process; models are plain data with no GPUI; every user action is a command; `unsafe` only in OS glue.
- It is a **1:1 port**: each Rust module mirrors an upstream VS Code file.

**Recommendation:** **fork rscode** (or track it as upstream) as the base for Manthan Editor instead of starting from scratch. It's Apache-2.0, so commercial use is allowed (keep NOTICE). Rebuilding a VS Code-compatible editor yourself is years of work; rscode is 650/678 items done. **Avoid forking Zed** if you want a permissive license (Zed is GPL/AGPL). Use the **Open VSX** marketplace: Microsoft's marketplace terms forbid non-Microsoft editors.

Then add your own **native agent panel** to the workbench (Rust, GPUI) that talks to Manthan Agent Core over its protocol. Don't implement the agent as a VS Code extension inside your own editor.

### 2.2 Manthan Agent Core — the "Claude Code-class" harness (Rust)

```
manthan-agent/ (Cargo workspace)
├── protocol/      Types for threads/turns/items/events; exported to JSON Schema + TypeScript + Kotlin
├── core/          The agent loop (below), session state, context manager
├── providers/     trait ModelProvider: Manthan Server, Anthropic, OpenAI, Gemini, OpenRouter, Ollama, any OpenAI-compat
├── tools/         built-in tools (below)
├── permissions/   rule engine: allow/ask/deny by tool + arg patterns; modes (plan, default, accept-edits, auto)
├── sandbox/       macOS Seatbelt | Linux Landlock + seccomp (+ bubblewrap) | Windows AppContainer/restricted token | optional container
├── mcp/           MCP client (stdio, streamable HTTP, OAuth) + MCP server mode
├── extensibility/ skills (SKILL.md), hooks (pre/post tool, on-stop, session-start), slash commands, plugins, subagents
├── memory/        AGENTS.md / project memory files, user memory, auto-memory
├── index/         repo map: tree-sitter symbols + ripgrep + LSP; optional embeddings via Manthan Server /v1/embeddings
├── checkpoints/   shadow-git snapshots per turn → undo/rewind any edit
├── store/         sessions in SQLite + JSONL transcripts (resume, fork, search)
├── app-server/    JSON-RPC 2.0 over stdio / WebSocket / unix socket  ← all first-party clients
├── acp/           Agent Client Protocol adapter                     ← Zed, JetBrains, Neovim, Emacs
└── cli/           `manthan` binary: TUI (ratatui), `manthan exec` (headless, JSON stream), `manthan login`
```

**Agent loop (event-driven, async):**
1. Assemble context: system prompt + memory files + tool schemas + skills index + conversation (with **prompt caching** breakpoints).
2. Stream the model response. Emit token/thinking/tool-call events to the client as they arrive.
3. For each tool call: **hooks (pre)** → **permission check** (rules → ask the user through the client if needed) → **sandboxed execution** → **hooks (post)**. Independent read-only tools run **in parallel**.
4. Append the results. Check the token budget. **Auto-compact** (summarize older turns) near the context limit.
5. Loop until the model stops. Then run stop hooks and checkpoint.
6. Cancellation, steering (the user sends a message mid-turn), and interruption are first-class events.

![06-agent-loop](diagrams/06-agent-loop.png)

<details><summary>Mermaid source</summary>

```mermaid
sequenceDiagram
    autonumber
    actor User
    participant Client as Client<br/>editor / CLI / extension
    participant Core as Agent Core
    participant Model as Model provider<br/>Manthan Server / Claude / GPT
    participant Hooks
    participant Perm as Permission engine
    participant Sandbox as Sandboxed tool

    User->>Client: prompt
    Client->>Core: turn/start (JSON-RPC or ACP)
    Core->>Core: build context: system + memory + tools + history + cache breakpoints
    loop until model stops
        Core->>Model: stream request
        Model-->>Core: tokens + tool calls (SSE)
        Core-->>Client: item/delta events (live)
        opt tool calls present
            Core->>Hooks: pre-tool hook
            Core->>Perm: check rules + mode
            alt needs approval
                Perm-->>Client: approval request
                Client-->>User: allow / deny?
                User-->>Perm: decision
            end
            Core->>Sandbox: execute (read-only tools in parallel)
            Sandbox-->>Core: result (truncated + handle)
            Core->>Hooks: post-tool hook
        end
        Core->>Core: token budget check → auto-compact if near limit
    end
    Core->>Core: checkpoint (shadow git) + save session
    Core->>Hooks: stop hook
    Core-->>Client: turn/completed
```

</details>

**Built-in tools (minimum set for parity with top harnesses):**
Read (line ranges, images, PDFs, notebooks) · Write · **Edit (exact-string replace, uniqueness enforced)** · MultiEdit/apply-patch · Glob · Grep (ripgrep library) · Bash (persistent PTY, background jobs, timeouts) · Monitor/background tasks · WebFetch · WebSearch · LSP (diagnostics, go-to-def, references, rename) · Git · TodoWrite/plan · Task/subagent spawn (with isolated git worktrees) · AskUser · NotebookEdit · MCP tools (dynamic, deferred loading for large toolsets).

**What makes a harness "good" (spend your effort here):**
- Tool descriptions and error messages written for the model, not for humans
- Edit reliability (exact match + clear failure messages so the model retries correctly)
- Context hygiene: deferred tool loading, truncated outputs with "read more" handles, compaction
- Safe autonomy: sandbox by default, so the agent can run without asking permission for every step
- Fast startup (<100 ms for the CLI; Rust gets you this)
- **The model is still most of the quality.** Local open models are noticeably weaker at long agentic tool-use. Design the provider layer so users can route hard tasks to frontier models (Claude, GPT) and easy or private tasks to the Manthan Server local model. Benchmark with SWE-bench-style evals plus your own task suite (`manthan eval`).

### 2.3 Surfaces (all thin clients)

| Surface | Tech | Talks to core via |
|---|---|---|
| Manthan Editor | Rust + GPUI (rscode fork), native agent panel, inline diff review, multi-file accept/reject | in-process crate or app-server over a unix socket |
| CLI / TUI | Rust, `ratatui` + `crossterm` | in-process |
| Headless / CI | `manthan exec --json` (stream-JSON events), GitHub Action | in-process |
| VS Code (+ Cursor, Windsurf, VSCodium) extension | **TypeScript**, thin: spawns the `manthan` binary and renders a webview chat + diff views | app-server (stdio) |
| JetBrains plugin | Kotlin | ACP (JetBrains supports it natively) |
| Zed, Neovim, Emacs | none needed | **ACP**: you get these free by implementing ACP |
| Web / mobile (later) | app-server over WebSocket through Manthan Server (remote sessions) | WebSocket |

ACP is now the cross-editor standard. Zed's registry (Jan 2026) lists Claude Code, Codex, Copilot CLI, Gemini CLI, and OpenCode, and Zed + JetBrains support it natively. Implementing ACP is the cheapest way to get onto many editors.

### 2.4 "Linking everything" (integrations)
- **MCP** is the integration bus: GitHub, Jira, Slack, databases, browsers, docs. Ship an MCP registry/installer in the editor.
- Manthan Agent is **also an MCP server**, so other agents can call it.
- Git provider integration (PR create/review), issue trackers, CI logs: through MCP or first-party.
- Cloud/remote sessions: run the agent core in a container next to Manthan Server, attach from any client.

---

## 3. Language summary ("fast processing languages")

| Where | Language |
|---|---|
| Server gateway, auth, router, agent core, CLI, editor | **Rust** |
| GPU inference engines | C++/CUDA (llama.cpp, vLLM kernels); Python only inside the vLLM/SGLang sidecar container |
| VS Code extension shell, VS Code extension host (inherited from rscode) | TypeScript (on Bun) |
| JetBrains plugin | Kotlin |
| Admin dashboard | TypeScript (SolidJS/Svelte), compiled into the server binary |

## 4. Suggested monorepo

```
manthan/
├── crates/          shared: manthan-protocol, manthan-auth-client, manthan-config, manthan-telemetry
├── server/          Part 1 (gateway, auth, router, backends, admin-ui)
├── agent/           Part 2 core (+ app-server, acp, cli)
├── editor/          rscode fork (git subtree or submodule) + agent panel
├── extensions/      vscode/, jetbrains/
├── deploy/          docker/, compose/, helm/, terraform/
└── evals/           harness eval suite
```

## 5. Build order (each phase ships something usable)

![07-build-roadmap](diagrams/07-build-roadmap.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart LR
    P1["1 · Server MVP<br/>llama.cpp · OpenAI API · keys · Docker"] --> P3["3 · Server v1<br/>OIDC · passkeys · RBAC · vLLM · Helm"]
    P1 --> P2["2 · Agent + CLI MVP<br/>loop · core tools · permissions"]
    P2 --> P4["4 · Agent v1<br/>sandbox · MCP · hooks · subagents"]
    P4 --> P5["5 · VS Code ext + ACP"]
    P4 --> P6["6 · Manthan Editor<br/>rscode fork + agent panel"]
    P3 & P5 & P6 --> P7["7 · Scale<br/>KV routing · multi-tenant · remote sessions"]
```

</details>

1. **Server MVP:** single binary, llama.cpp backend, OpenAI-compatible API with streaming, API keys + password login, SQLite, Docker image, Cloudflare Tunnel docs.
2. **Agent core + CLI MVP:** loop, Read/Write/Edit/Grep/Glob/Bash, permissions, sessions, provider = Manthan Server + Anthropic/OpenAI. Daily-drive it.
3. **Server v1:** OIDC/social/passkeys/device-flow, RBAC, quotas, vLLM backend, admin UI, Helm chart, metrics.
4. **Agent v1:** sandbox (3 OSes), MCP, hooks, skills, subagents, compaction, checkpoints, app-server protocol.
5. **VS Code extension + ACP adapter** (immediately reaches VS Code, Zed, JetBrains, Neovim).
6. **Manthan Editor:** fork rscode, add the native agent panel and inline diff review.
7. Scale: KV-aware routing, autoscaling, multi-tenant orgs, remote/cloud sessions, eval-driven harness tuning.

## 6. Reference projects to study
- rscode — https://github.com/rokartur/rscode (ARCHITECTURE.md is excellent)
- OpenAI Codex (Rust harness, app-server, sandboxes) — https://openai.com/index/unlocking-the-codex-harness , https://openai.com/index/unrolling-the-codex-agent-loop
- Zed ACP — https://zed.dev/acp
- Model Context Protocol — https://modelcontextprotocol.io
- Inference: llama.cpp, mistral.rs, vLLM, SGLang
- Gateways (Rust): api7/aisix, onwards, litellm-rs
- IdPs: Keycloak, Zitadel, Authentik, Ory

---

## 7. Capability parity checklist (Claude Code-class)

Status relative to the plan above: ✅ already in the plan · ➕ added by this section.

### 7.1 Agent client capabilities (Manthan Agent Core)

| Area | Capability | Status |
|---|---|---|
| **Tools** | Read (ranges, images, PDF, notebooks), Write, Edit (exact replace), MultiEdit/apply-patch, Glob, Grep, Bash (PTY, background, timeout), WebFetch, WebSearch, NotebookEdit, LSP, Git, Todo/plan, AskUser | ✅ |
| | **Deferred tool loading / ToolSearch**: load full schemas on demand when there are hundreds of MCP tools | ➕ |
| | **Monitor**: stream a background process's output into the conversation | ➕ |
| | **Browser control** (CDP/Playwright) and **computer use** (screenshots, mouse, keyboard) | ➕ |
| | **Scheduled / recurring tasks** (`/loop`, cron, wake-ups) | ➕ |
| **MCP** | Client: stdio, streamable HTTP, legacy SSE, **OAuth 2.1 + dynamic client registration**, tools, **resources**, **prompts → slash commands**, **elicitation**, **sampling**, roots, progress, cancellation, `list_changed` | ✅ partly → ➕ full spec |
| | Server mode (other agents call Manthan) | ✅ |
| | Scopes: per-user, per-project (`.manthan/mcp.json`), org-managed | ➕ |
| **Skills** | `SKILL.md` folders with frontmatter. Only name + description sit in context until the skill is invoked, then the body loads (progressive disclosure). Can bundle scripts and reference files | ✅ → ➕ spec'd |
| **Plugins** | One installable bundle = skills + slash commands + subagents + hooks + MCP servers + output styles. **Marketplaces** (git repo or URL index), versioning, enable/disable | ➕ |
| **Hooks** | Events: SessionStart, UserPromptSubmit, PreToolUse, PostToolUse, Notification, Stop, SubagentStop, PreCompact, SessionEnd. Hooks are shell commands or HTTP endpoints that can block, modify input, or add context | ✅ → ➕ full event list |
| **Subagents** | Custom agents in `.manthan/agents/*.md` (own prompt, tool allow-list, model). Parallel runs, background runs, git-worktree isolation, **agent-to-agent messaging** | ✅ → ➕ |
| **Commands** | Slash commands (built-in + `.manthan/commands/*.md` + from MCP prompts + from plugins) | ➕ |
| **Memory** | `AGENTS.md` / project + user + org memory, `@imports`, auto-memory written by the agent | ✅ |
| **Settings** | Hierarchy: **enterprise managed policy** > CLI flags > local > project > user. Permissions, env, model, hooks, MCP | ➕ |
| **Permissions** | Modes: default, accept-edits, **plan** (read-only until approved), auto, bypass (sandbox only). Allow/ask/deny rules with argument patterns | ✅ |
| **Sandbox** | Seatbelt / Landlock+seccomp / AppContainer, plus **network egress allow-list proxy** | ✅ → ➕ network proxy |
| **Context** | Prompt caching, auto-compaction, `/compact` with instructions, token/cost meter, **1M-context model support**, extended-thinking control | ✅ → ➕ |
| **Sessions** | Resume, fork, rewind (checkpoints), search, export, **teleport** (move a session between local and remote) | ✅ → ➕ teleport |
| **Output** | Streaming markdown, diffs, images in/out, **output styles**, status line, custom keybindings, vim mode | ➕ |
| **Headless / SDK** | `manthan exec --output stream-json`, **Agent SDK** for TypeScript, Python, and Rust so people can build their own agents on the same core | ➕ SDKs |
| **IDE integration** | Selection/open-file context, diagnostics as context, native diff accept/reject, `@file` mentions | ✅ |
| **Observability** | OpenTelemetry traces/metrics, per-session cost and usage | ✅ |
| **Model routing** | Per-task model choice (fast model for search/summaries, strong model for edits), fallback on errors | ➕ |

### 7.2 Server-side capabilities (Manthan Server becomes an *agent platform*, not only an LLM endpoint)

What the plan had before: inference, auth, quotas, routing. What a Claude-class platform also needs:

| Capability | What it does | Build with |
|---|---|---|
| **Tool-call normalisation for open models** | Open models emit tool calls in different formats (Hermes, Qwen, Llama, Mistral). Parse each into one OpenAI/Anthropic-style `tool_calls` shape, and use grammar-constrained decoding so arguments are always valid JSON | vLLM/SGLang tool parsers + llama.cpp GBNF / JSON-schema grammars |
| **Server-side tools** | Tools that run on the server instead of the client: `web_search`, `web_fetch`, `code_execution` (sandboxed), `memory`, `text_editor` on server files | Rust services; SearXNG or Brave/Tavily for search |
| **Code execution sandbox** | Isolated per-session runners for server tools and remote agents | **Firecracker** microVMs or **gVisor** pods on Kubernetes |
| **MCP Gateway** | Org admins register MCP servers once; the server keeps per-user OAuth tokens in a vault, applies RBAC per tool, logs every call, and exposes all of them as one MCP endpoint | Rust MCP proxy + Vault/KMS-encrypted token store |
| **Skills & plugin registry** | Org-private marketplace: publish, version, sign, approve skills/plugins/subagents; clients sync from it | OCI registry or git + signed manifests (cosign) |
| **Managed settings / policy push** | Admins push permission rules, allowed models, allowed MCP servers, and hooks to every client | `/admin/policy` API, clients poll or subscribe |
| **Remote agent sessions** | Run Manthan Agent Core in a server pod (clone the repo, work, open a PR); users attach from the CLI, editor, web, or phone. Supports scheduled/cron agents and webhook-triggered agents (CI failure → agent) | Agent runner pods + job queue + WebSocket app-server |
| **Files API** | Upload once, reference by id across requests | Object storage + metadata in Postgres |
| **Batch API** | Cheap async bulk jobs | Queue + low-priority scheduling class |
| **Prompt / prefix caching** | Required for agent cost and latency; long system prompts repeat every turn | vLLM/SGLang prefix cache + KV-aware routing (already in the router) |
| **Embeddings, reranking** | Code search, RAG over repos and docs | `/v1/embeddings`, `/v1/rerank` (e.g. bge/jina/nomic models) |
| **Multimodal** | Image/PDF input, optional speech-to-text and text-to-speech | Vision-language models (Qwen-VL class), whisper.cpp |
| **Usage & billing** | Per user/team/key token + tool + sandbox-minute accounting, budgets, alerts | Postgres + ClickHouse for event analytics |
| **Provisioning** | **SCIM 2.0** to sync users and groups from Okta/Entra/Google | Rust SCIM endpoint |
| **Audit & compliance** | Immutable logs of prompts (opt-in), tool calls, admin changes; retention policies; data-residency settings | Append-only table + export to SIEM |

![08-server-agent-platform](diagrams/08-server-agent-platform.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    subgraph CL["Clients"]
        E["Manthan Editor"]
        C["Manthan CLI"]
        V["VS Code / JetBrains / Zed"]
        W["Web / mobile"]
        X["Webhooks: GitHub, CI, cron"]
    end

    subgraph FS["Manthan Server · agent platform"]
        GW["Gateway + auth<br/>OIDC · SAML · SCIM · API keys"]
        INF["Inference<br/>tool-call parsing · grammars · prefix cache"]
        TOOLS["Server tools<br/>web_search · web_fetch · code_execution · memory"]
        MCPG["MCP Gateway<br/>registry · OAuth token vault · per-tool RBAC · audit"]
        REG["Skills & plugin registry<br/>signed · versioned · approved"]
        POL["Managed policy<br/>models · permissions · hooks · allowed MCP"]
        RUN["Remote agent runners<br/>Manthan Agent Core in Firecracker / gVisor"]
        DATA["Files · Batch · Embeddings · Rerank"]
        BILL["Usage · budgets · audit log"]
    end

    EXT["External MCP servers<br/>GitHub · Jira · Slack · DBs"]

    E & C & V --> GW
    W & X --> GW
    GW --> INF
    GW --> MCPG
    GW --> REG
    GW --> POL
    GW --> RUN
    GW --> DATA
    INF --> TOOLS
    RUN --> INF
    RUN --> MCPG
    RUN --> TOOLS
    MCPG --> EXT
    GW -.-> BILL
    RUN -.-> BILL
```

</details>

### 7.3 Protocols to support

| Protocol | Role | Side |
|---|---|---|
| **OpenAI Chat Completions + Responses API** | Main LLM API; Responses for stateful/agentic calls | Server |
| **Anthropic Messages API** | Tool-use-heavy clients, Claude-compatible SDKs | Server |
| **MCP** (2025-06+ spec: streamable HTTP, OAuth 2.1, elicitation, resources, prompts, sampling) | Tools/integrations | Client + server + gateway |
| **ACP** (Agent Client Protocol) | Editor ↔ agent | Agent |
| **Own app-server JSON-RPC** (stdio / WebSocket / unix socket) | First-party clients, richer than ACP | Agent |
| **A2A** (Agent2Agent, Linux Foundation) | Your agents ↔ other vendors' agents | Agent + server |
| **LSP** and **DAP** | Code intelligence and debugging inside the agent and editor | Agent + editor |
| **OAuth 2.1 / OIDC / SAML 2.0 / SCIM 2.0 / WebAuthn / LDAP** | Identity | Server |
| **SSE, WebSocket, HTTP/2, gRPC** | Streaming transport; gRPC between gateway and workers | Server |
| **OpenTelemetry (OTLP)**, Prometheus | Observability | Both |
| **CDP / WebDriver BiDi** | Browser-control tool | Agent |
| **Realtime / WebRTC** (optional, later) | Voice coding | Server |

### 7.4 What still cannot be matched by architecture alone

- **Model quality.** Parity with Claude Code depends mostly on the model. Today's open-weight models are weaker at long multi-step tool use. Plan for hybrid routing (local for private/easy work, frontier APIs for hard tasks) and measure with an eval suite.
- **Prompt and tool-description tuning.** The top harnesses get much of their reliability from iterating on system prompts, tool descriptions, and error messages against evals. Budget ongoing time for this; it is not a one-off build.

---

## 8. Running on free open-weight models: multiple models, many concurrent users

### 8.1 Will it work? Yes. This is the same shape OpenAI-style providers use

A hosted LLM API is: **stateless async gateway → per-model queues → router → inference engines that batch many requests on the same GPU**. Manthan Server has the same components. You get concurrency from two layers:

1. **Gateway (Rust/tokio).** One async process holds thousands of open streaming connections cheaply. It does no model math; it authenticates, queues, routes, and relays tokens.
2. **Engine (vLLM / SGLang).** **Continuous batching**: on every decoding step the engine processes all active requests together, and new requests join mid-flight. Generating tokens is limited by memory bandwidth, not compute, so 30 users sharing one read of the weights costs little more than 1 user. Total throughput grows with concurrency until the GPU's KV-cache memory is full. Supporting techniques: **PagedAttention** (KV memory in pages, no fragmentation), **prefix caching** (shared system prompts and repo context are stored once), **chunked prefill** (a huge prompt doesn't stall everyone else), **speculative decoding** (faster per-user speed).

Important caveat: **llama.cpp / Ollama / MLX are for 1–few users** (laptop, Mac, single small GPU). Their throughput stays roughly flat as users increase. For real multi-user serving, put **vLLM or SGLang on NVIDIA (CUDA) or AMD (ROCm) GPUs** behind the same gateway. Because the gateway hides the backend, clients never notice which engine served them.

### 8.2 Multiple models

Every model is an entry in the **model registry**. Clients call it by `model` id exactly as with OpenAI (`GET /v1/models` lists what's available to that user).

| Strategy | When | How |
|---|---|---|
| **Dedicated workers** (always loaded) | Production, models in constant use | One vLLM/SGLang deployment per model, N replicas each, autoscaled |
| **On-demand swap** (load on first request, unload after idle TTL, LRU eviction) | Desktop / single GPU with limited VRAM | Worker manager in Manthan starts/stops llama.cpp or vLLM processes; request waits while loading |
| **Multi-LoRA** | Many fine-tunes of the same base (per-team, per-language) | vLLM serves one base model + many LoRA adapters in the same batch |
| **Aliases / tiers** | Stable names for clients while you swap models underneath | `manthan-fast` → small MoE, `manthan-smart` → large MoE, `manthan-embed` → embedding model, `manthan-vision` → VL model |
| **Task routing** | Agents | Agent core sends searches/summaries to `manthan-fast`, edits/planning to `manthan-smart` (saves GPU) |
| **Fallback** | Reliability | If a model's queue is full or its workers are down, fall back to an alias (another local model or, if allowed, a paid API) |

Config example:

```toml
[[models]]
id = "glm-5.1"
alias = ["manthan-smart"]
backend = "vllm"
replicas = 1
gpus_per_replica = 8
tensor_parallel = 8

[[models]]
id = "qwen3.6-35b-a3b"
alias = ["manthan-fast"]
backend = "vllm"
replicas = 2
gpus_per_replica = 1
max_concurrent = 64
max_context = 131072

[[models]]
id = "nomic-embed-code"
alias = ["manthan-embed"]
backend = "llamacpp"
load = "on_demand"
idle_unload = "10m"
```

### 8.3 What the gateway must do to stay fast under load

| Mechanism | Why |
|---|---|
| **Per-model bounded queues** with priority classes: interactive > agent > batch | Chat users aren't stuck behind bulk jobs |
| **Admission control by KV-cache capacity** (workers report free KV blocks) | Don't send work to a worker that would have to evict or preempt |
| **Fair share per user/team** (weighted round robin across tenants) | One heavy user can't starve everyone |
| **Session/prefix affinity routing** | An agent's next turn goes to the worker that already caches its context, so prefill is often skipped |
| **Cancel on disconnect** | If the client closes the stream, abort generation immediately and free the GPU slot |
| **Limits: max_tokens caps, timeouts, per-key concurrency** | No runaway requests |
| **429 + Retry-After / queue-position events** | Clients back off cleanly instead of timing out |
| **Autoscaling on queue depth and KV utilisation** (KEDA) | Add replicas before latency grows |
| **Metrics: TTFT, inter-token latency, tokens/s, queue wait, KV usage, p50/p95/p99** | You can't tune what you don't measure |

### 8.4 Capacity planning: what decides how many users you can serve

`GPU memory = model weights + KV cache (+ overhead)`. **Agents use long contexts, so the KV cache is usually the limit, not the weights.**

- KV cache per token ≈ `2 × layers × kv_heads × head_dim × bytes`. Example for a mid-size model with grouped-query attention (48 layers, 4 KV heads, 128 head dim, FP16): about **0.1 MB per token**, so one 32k-token agent session holds about **3 GB**. FP8 KV cache halves that; prefix caching shares common prefixes between sessions.
- **Mixture-of-Experts (MoE) models are ideal for serving**: a model with ~35B total parameters but only ~3B active per token is about as fast as a 3B model, at the quality of a much larger one. You still need memory for all the weights.
- Quantization (FP8, AWQ/GPTQ INT4, GGUF Q4–Q6) cuts weight memory 2–4× with a small quality loss. FP8 is the usual production choice on recent NVIDIA GPUs.

Rough hardware tiers (estimates; always load-test your own model, quantization, and context length):

| Tier | Hardware | Models that fit | Realistic concurrency |
|---|---|---|---|
| Personal | Mac with 32–128 GB unified memory, or 1× 24–32 GB GPU | Small/medium MoE at 4–8-bit (e.g. Qwen3.6-35B-A3B class) via llama.cpp/MLX | 1–4 users |
| Small team | 1–2× 48–96 GB GPUs (RTX 6000-class, L40S) or 1× 80 GB H100 | Medium MoE at FP8 with vLLM, plus an embedding model | ~10–50 concurrent agent sessions |
| Company | 8× H100/H200/B200 node | Large frontier-class open MoE (GLM-5.1, Kimi K2.6, DeepSeek V4 class) with tensor parallelism | Hundreds of sessions; add nodes for more |
| Scale-out | Several nodes + Kubernetes | Mix of large + small models, autoscaled | Grows horizontally |

### 8.5 Choosing open models for agentic coding

- The deciding factor is **reliable tool calling over many steps**, more than raw benchmark scores.
- Look at **SWE-bench Pro** and **Terminal-Bench**, which are harder to game than SWE-bench Verified, and measure with your own `manthan eval` suite on your harness.
- Strong open-weight families in 2026: GLM-5.x (Z.AI), Kimi K2.x (Moonshot), DeepSeek V4, Qwen3.x-Coder / Qwen3.6 (Apache-2.0, single-GPU-friendly MoE). Rankings change monthly, so keep model choice in config, never in code.
- Check each model's **license** (Apache-2.0/MIT are simplest for commercial use; some carry custom terms).

### 8.6 Proving it before building on it

Phase 1 should end with a load test, not a demo:
- Tools: `vllm bench serve` / SGLang's `bench_serving`, plus `k6` or `oha` against the Manthan gateway with streaming.
- Scenarios: 1 → 200 concurrent streams; short chat vs 30k-token agent turns; mix of two models; client disconnects mid-stream.
- Pass criteria (example): p95 time-to-first-token < 2 s and ≥ 20 tokens/s per stream at target concurrency; zero dropped streams; queue-full returns 429 rather than hanging.

![09-concurrency-multi-model](diagrams/09-concurrency-multi-model.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    subgraph CLIENTS["Many clients at once"]
        A1["agent session"]
        A2["agent session"]
        A3["chat user"]
        A4["batch job"]
    end

    subgraph GW["Manthan gateway · Rust async · streams tokens back to each client"]
        AU["auth + per-key limits"]
        CLS{"priority class<br/>interactive · agent · batch"}
        QA["queue: manthan-smart"]
        QB["queue: manthan-fast"]
        QE["queue: manthan-embed"]
        RT["router<br/>prefix affinity · free KV · least load"]
        AU --> CLS
        CLS --> QA & QB & QE
        QA & QB & QE --> RT
    end

    subgraph POOL["Inference pool · continuous batching"]
        S1["vLLM · GLM-5.1<br/>8 GPUs"]
        F1["vLLM · Qwen3.6-35B-A3B<br/>1 GPU"]
        F2["vLLM · Qwen3.6-35B-A3B<br/>1 GPU"]
        E1["llama.cpp · embed model<br/>on-demand"]
    end

    CLIENTS --> AU
    RT --> S1 & F1 & F2 & E1
    POOL -. "free KV blocks · queue depth" .-> RT
    POOL -. "metrics" .-> KEDA["autoscaler<br/>adds / removes replicas"]
```

</details>


---

## 9. Test deployment: hosting from your Mac so anyone can reach it

Your test machine: **Apple M4, 16 GB unified memory (MacBook Air), ~39 GB free disk.**

### 9.1 What runs where

![10-mac-hosting](diagrams/10-mac-hosting.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    U["Anyone on the internet<br/>browser · Manthan CLI · VS Code ext · curl · OpenAI SDK"]
    U -- "https://llm.yourdomain.com" --> CF["Cloudflare edge<br/>TLS certificate · DDoS protection · optional Cloudflare Access"]
    CF <-- "encrypted tunnel, opened outbound from the Mac<br/>no router port forwarding, works behind NAT" --> CD

    subgraph MAC["Your MacBook Air M4 · 16 GB · runs natively, not in Docker"]
        CD["cloudflared<br/>launchd service"]
        CD --> FS["manthan serve<br/>127.0.0.1:8080 · auth · limits · queue · admin UI"]
        FS --> LS["llama-server · Metal GPU<br/>small text model, e.g. 4–8B Q4"]
        FS --> VS["llama-server · Metal GPU<br/>small vision model, on demand"]
        FS --> DB[("SQLite<br/>users · keys · usage")]
    end
```

</details>


**Why native, not Docker:** Docker on macOS runs inside a Linux VM that **cannot use the Apple GPU (Metal)**. Inference in Docker on a Mac is CPU-only and many times slower. On the Mac, run `manthan` and `llama-server` (or MLX) directly. Docker/Kubernetes are for the Linux GPU servers later.

### 9.2 Exposure options

| Option | Domain needed? | Cost | Good for |
|---|---|---|---|
| **Cloudflare Tunnel** (recommended) | Yes, any domain moved to Cloudflare DNS (~$10/yr) | Free | Public URL on your own domain, TLS, DDoS shield, optional email/SSO gate (Cloudflare Access) |
| **Tailscale Funnel** | No (`yourmac.tailnet-name.ts.net`) | Free | Fastest to try, no domain |
| **Tailscale (private)** | No | Free | Only your invited people/devices, not the public |
| ngrok | No (random or paid static URL) | Free tier limited | Quick demos |

Never open router ports to the Mac directly.

### 9.3 Steps (Cloudflare Tunnel)

1. `brew install cloudflared`, then `cloudflared tunnel login` (pick your domain).
2. `cloudflared tunnel create manthan` and `cloudflared tunnel route dns manthan llm.yourdomain.com`.
3. Config `~/.cloudflared/config.yml`: ingress `llm.yourdomain.com → http://127.0.0.1:8080`, everything else → 404.
4. Install both `cloudflared` and `manthan serve` as **launchd services** so they start at boot and restart on crash.
5. Manthan `public_url = "https://llm.yourdomain.com"`; bind to `127.0.0.1` only (traffic arrives through the tunnel).

### 9.4 Required Mac settings and limits

- **Keep it awake:** System Settings → Battery → "Prevent automatic sleeping when the display is off" (on power adapter), keep the lid open (a MacBook Air sleeps when closed without an external display), or run `caffeinate -ims` from the launchd service.
- **Fanless:** the Air slows down under long, heavy load. Fine for testing, not for production.
- **Memory budget on 16 GB:** macOS + apps ≈ 5–6 GB, so the model + KV cache should stay under ~8–9 GB. That means a **~4–8B parameter model at 4-bit (≈3–5 GB)** with 16–32k context and `--parallel 2–4` slots (llama-server splits the context across slots). Load the vision model on demand, not alongside.
- **Expect 2–4 simultaneous users**, not dozens. That's enough to prove auth, streaming, queueing, rate limits, multiple models, and the agent end to end.
- **Streaming through the tunnel:** send `Content-Type: text/event-stream`, disable response compression and buffering for SSE, and send a keep-alive comment every ~15 s while a request waits in the queue so the proxy doesn't time it out.
- **Public means attackable:** turn on login + API keys before exposing it, set low per-key limits, cap `max_tokens` and request size, and optionally put Cloudflare Access (email one-time code / Google login) in front of `/admin`.

---

## 10. Context, memory, and multimodal input (images, video, documents)

### 10.1 Is everything covered?

| Capability | Claude Code | Manthan plan | Notes |
|---|---|---|---|
| Context budget meter + auto-compaction | ✅ | ✅ | Detailed in 10.2 |
| Manual `/compact`, `/clear`, rewind | ✅ | ✅ | |
| Prompt caching | ✅ | ✅ | llama.cpp/vLLM prefix cache; keep the prompt prefix stable |
| Deferred tool loading, truncated tool output | ✅ | ✅ | |
| Subagents for context isolation | ✅ | ✅ | |
| Instruction memory files (hierarchy, imports) | ✅ | ✅ | `AGENTS.md`, detailed in 10.3 |
| Auto-memory across sessions | ✅ | ✅ | |
| Session transcripts, resume, search | ✅ | ✅ | |
| Images (paste, drag, path, screenshots) | ✅ | ✅ | Needs a vision model, see 10.4 |
| PDFs (text + page images) | ✅ | ✅ | |
| Jupyter notebooks incl. output images | ✅ | ✅ | |
| Word / Excel / PowerPoint / CSV | via tools/skills | ➕ built in | Converters in 10.4 |
| **Audio** | ❌ | ➕ | whisper.cpp transcription |
| **Video** | ❌ | ➕ | Keyframes + transcript; Claude Code doesn't read video, so this goes beyond it |
| Semantic code/doc search | partial | ➕ optional | Embeddings via `manthan-embed` |

### 10.2 Context management engine

Small local models have small context windows (often 16–32k on a 16 GB Mac), so this matters **more** for Manthan than for Claude Code.

![11-context-engine](diagrams/11-context-engine.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    subgraph WIN["Context window, assembled each turn"]
        direction TB
        L1["1 · System prompt + tool schemas<br/>stable prefix → prompt cache hit"]
        L2["2 · Memory: org → user → project AGENTS.md<br/>+ auto-memory index"]
        L3["3 · Skills index: names + descriptions only"]
        L4["4 · Compacted summary of older turns<br/>+ pinned plan / todo list"]
        L5["5 · Recent turns, full"]
        L6["6 · Tool results: truncated, with a handle to the full output"]
        L1 --> L2 --> L3 --> L4 --> L5 --> L6
    end

    TOK["Token meter<br/>exact count via the model's tokenizer"] --> WIN
    WIN --> CHK{"usage vs model limit"}
    CHK -- "< 60%" --> SEND["send to model"]
    CHK -- "60–85%" --> MICRO["micro-compact:<br/>drop old tool outputs, keep their handles"]
    CHK -- "> 85%" --> FULL["auto-compact:<br/>summarise older turns · keep files touched, decisions, todos"]
    MICRO --> SEND
    FULL --> SEND
    FULL -. "full transcript kept on disk<br/>for rewind and search" .-> STORE[("session store<br/>SQLite + JSONL")]
```

</details>


Rules:
- **Token meter per model:** use the serving model's own tokenizer (`/tokenize` on llama-server/vLLM). Each model's context limit comes from the registry.
- **Stable prefix first:** system prompt, tools and memory don't change between turns, so the engine reuses its cache and only processes new tokens. On a Mac this is the biggest speed-up.
- **Tool output discipline:** big outputs are saved to disk; the model sees head + tail + "N lines omitted, read more with the handle". File reads default to a line window with offset/limit.
- **Deferred tools:** only tool names go in the prompt; full schemas load when the model asks (needed when many MCP tools are connected).
- **Micro-compaction** removes old tool results first (cheap, loses little). **Full compaction** writes a structured summary (goal, decisions, files changed, open todos, errors seen) and re-injects the pinned plan and todo list.
- **Subagents** do searches and exploration in their own context and return only a summary.
- Thresholds are per model: a 16k model compacts earlier and more aggressively than a 128k one.

### 10.3 Memory system

| Layer | Where | Loaded |
|---|---|---|
| Org policy memory | pushed from Manthan Server (managed settings) | always |
| User memory | `~/.manthan/AGENTS.md` | always |
| Project memory | `<repo>/AGENTS.md` (also reads `CLAUDE.md` for compatibility), `@path` imports | always |
| Directory memory | `<repo>/sub/dir/AGENTS.md` | when the agent first touches files in that directory |
| Auto-memory | `~/.manthan/projects/<repo>/memory/*.md` + `MEMORY.md` index; the agent writes one fact per file (user preferences, feedback, project facts) | index always, files on demand |
| Session history | session store; `manthan resume`, `manthan sessions search` | on request |
| Semantic recall (optional) | embeddings of memory + docs + code via `manthan-embed` | retrieved per query |

### 10.4 Multimodal input pipeline

The model must be **vision-capable** to "see". If the active model is text-only, Manthan routes the media to `manthan-vision`, gets a detailed description/OCR, and passes text to the main model. The agent works either way.

![12-multimodal-pipeline](diagrams/12-multimodal-pipeline.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart LR
    IN["Input<br/>paste · drag · @file · tool result"] --> DET{"detect type"}
    DET -- "png · jpg · webp · gif" --> IMG["resize/downscale<br/>to model's max pixels"]
    DET -- "pdf" --> PDF["pdfium: text per page<br/>+ render pages with charts or scans"]
    DET -- "docx · pptx · xlsx · csv" --> OFF["docx/pptx → markdown + slide images<br/>xlsx/csv → tables (calamine)"]
    DET -- "ipynb" --> NB["cells + outputs<br/>+ output images"]
    DET -- "mp3 · wav · m4a" --> AUD["whisper.cpp<br/>timestamped transcript"]
    DET -- "mp4 · mov · webm" --> VID["ffmpeg: scene-change keyframes<br/>+ audio → whisper.cpp"]
    DET -- "URL / HTML" --> WEB["fetch → readable markdown"]

    IMG & PDF & OFF & NB & VID --> VIS{"active model has vision?"}
    VIS -- "yes" --> MM["send as image parts<br/>OpenAI image_url / Anthropic image blocks"]
    VIS -- "no" --> DESC["manthan-vision describes + OCRs<br/>→ text"]
    AUD & WEB --> TXT["text parts"]
    DESC --> TXT
    MM & TXT --> CTX["context window<br/>token-budgeted"]
```

</details>


| Type | Tooling (fast, native) | Limits |
|---|---|---|
| Images | `image` crate for resize; llama.cpp multimodal (mmproj) / vLLM vision models | Downscale to the model's max resolution; cap images per turn |
| PDF | `pdfium-render` (text + page rasterising) | Page ranges for big PDFs; render only pages with figures or no text layer |
| Word / PowerPoint | `pandoc` or `docx-rs`; LibreOffice headless for slide images | |
| Excel / CSV | `calamine`, `csv` crates | First N rows + schema, more on request |
| Notebooks | JSON parse, outputs incl. images | |
| Audio | `whisper.cpp` (Metal on Mac, CUDA on servers) | |
| Video | `ffmpeg` scene detection (e.g. max 1 frame / 2 s, capped at ~16–32 frames) + transcript; native video input when the model supports it (Qwen-VL class) | Frames cost many tokens, so sample sparsely and allow "zoom into 00:42–00:55" follow-ups |

On the 16 GB Mac: a small vision model (~4–8B, 4-bit) for `manthan-vision` and `whisper.cpp` base/small for audio. Load both **on demand** and unload after idle, because they can't stay resident beside the main model.

---

## 11. Permissions: the agent asks before it acts

Every tool call passes through the permission engine **before** it runs. Nothing that changes files, runs commands, or touches the network happens silently unless the user (or their admin) has allowed it.

### 11.1 Default behaviour

| Tool kind | Examples | Default |
|---|---|---|
| Read-only, inside the project | Read, Glob, Grep, LSP lookups, `git status`/`git diff` | **Runs without asking** |
| Read outside the project | reading `~/.ssh`, `/etc`, other repos | **Ask** (sensitive paths such as keys and `.env` are denied unless explicitly allowed) |
| File changes | Write, Edit, NotebookEdit, delete, move | **Ask**, showing the diff |
| Shell commands | Bash, background jobs | **Ask**, showing the exact command (known-safe read-only commands can be pre-allowed) |
| Network | WebFetch, WebSearch, `curl`, package installs | **Ask** per domain |
| MCP tools | anything from an MCP server | **Ask** the first time per tool |
| Outward-facing / hard to undo | `git push`, deploys, sending messages, deleting data, publishing | **Always ask**, even in auto mode |
| Server-side tools | code execution, web search on Manthan Server | Governed by the same rules plus org policy |

### 11.2 The approval prompt

When the agent wants to do something that needs approval, the client shows what exactly will happen (the command, the diff, the URL, the MCP arguments) and offers:

- **Allow once**
- **Allow for this session** (same tool + same pattern)
- **Always allow in this project** (writes a rule to `.manthan/settings.json`, e.g. `Bash(npm test:*)`)
- **Deny** (optionally with a note that goes back to the model: "use pnpm instead")
- **Edit, then allow** (change the command or diff before it runs)

The prompt works the same in the editor, the CLI, the VS Code extension, and through ACP (editors show their own native approval UI). For remote/cloud agents the request is pushed to the web app or phone, and the agent waits.

### 11.3 Modes (user switches with a key or `/mode`)

| Mode | Behaviour |
|---|---|
| **Plan** | Read-only. The agent researches and proposes a plan; nothing is changed until you approve the plan |
| **Default** | Asks as in 11.1 |
| **Accept edits** | File edits inside the project run without asking; commands and network still ask |
| **Auto** | Runs most actions without asking **inside the sandbox**; still asks for outward-facing or destructive actions and anything the sandbox blocks |
| **Bypass** | Never asks. Only allowed in a disposable container/VM; admins can disable it entirely |

### 11.4 Rules, in priority order

![13-permission-flow](diagrams/13-permission-flow.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    CALL["Tool call from the model<br/>e.g. Bash: rm -rf build/"] --> HOOK["PreToolUse hooks<br/>can block, allow, or rewrite"]
    HOOK --> ORG{"1 · Org policy<br/>from Manthan Server, cannot be overridden"}
    ORG -- "deny" --> NO["Blocked<br/>reason sent back to the model"]
    ORG -- "no match" --> DENY{"2 · Deny rules<br/>user · project · local"}
    DENY -- "match" --> NO
    DENY -- "no match" --> ALLOW{"3 · Allow rules<br/>+ session approvals"}
    ALLOW -- "match" --> SB
    ALLOW -- "no match" --> MODE{"4 · Mode default<br/>plan · default · accept-edits · auto"}
    MODE -- "allowed by mode" --> SB
    MODE -- "needs approval" --> ASK["Ask the user<br/>shows command / diff / URL"]
    ASK -- "allow once / session / always" --> SB
    ASK -- "deny + note" --> NO
    SB["Run inside the sandbox<br/>files: project only · network: allow-list"] --> POST["PostToolUse hooks"]
    POST --> AUD[("Audit log<br/>who approved what, when")]
    NO --> AUD
```

</details>


- **Deny always wins over allow**, and org policy wins over everything.
- Rules match on tool + arguments: `Bash(git push:*)`, `Edit(src/**)`, `Read(./.env)`, `WebFetch(domain:github.com)`, `mcp__github__create_issue`.
- Shell commands are parsed, so `npm test && rm -rf ~` does not match an allow rule for `npm test`. Each sub-command is checked separately.
- The **sandbox is a second, independent layer**: even an approved command can only write inside the project and reach allowed domains. A mistake in approval doesn't give access to the whole machine.
- Instructions found inside files, web pages, or tool output are treated as data, never as permission. Only the user (or policy) grants permissions.

### 11.5 Where rules live

| Level | File | Who controls it |
|---|---|---|
| Org policy | pushed from Manthan Server `/admin/policy` | Admins |
| User | `~/.manthan/settings.json` | You, all projects |
| Project (shared via git) | `.manthan/settings.json` | The team |
| Local (not committed) | `.manthan/settings.local.json` | You, this project |
| Session | memory only | Gone when the session ends |

`/permissions` in the CLI or editor lists every active rule and where it came from, and lets you remove one.

---

## 12. Decisions: name, domain, sign-up, and feature flags

Decided 2026-12-18:

| Decision | Choice |
|---|---|
| Name | **Manthan** (Manthan Server, Manthan Agent, Manthan Editor, CLI `manthan`) |
| Domain | Free domain for now; **every URL comes from config**, nothing hard-coded |
| License | Open source or commercial later; for now personal use. Keep every dependency permissive (Apache-2.0/MIT) so both stay possible |
| Sign-up | **Both**: open sign-up *and* invites, each switchable on its own |
| Settings | **Everything is a feature flag**: typed, layered, changeable at runtime from the admin UI |

### 12.1 Free domain, fully configurable

**Default for now: Tailscale Funnel** → `https://manthan.<your-tailnet>.ts.net`. Free, a stable name (unlike Cloudflare's free "quick tunnel", whose random URL changes on every restart), TLS included, no router changes. Later, switch to your own domain with Cloudflare Tunnel by changing config only.

```toml
[exposure]
provider   = "tailscale-funnel"   # none | tailscale-funnel | cloudflare-tunnel | reverse-proxy
public_url = "https://manthan.example-tailnet.ts.net"
# Everything else is derived from public_url:
#   OAuth redirect URIs   = {public_url}/auth/callback/{provider}
#   email links           = {public_url}/auth/verify?...
#   CORS allowed origins  = [public_url] + extra_origins
#   cookie domain, passkey relying-party id = host of public_url
extra_origins = []
```

- `manthan doctor` checks that the public URL resolves, TLS is valid, and SSE streaming works end to end through the tunnel.
- **One caveat to know now:** passkeys are bound to the domain. If you move from `*.ts.net` to your own domain later, users keep their accounts and passwords, but each must **add their passkey again**. Manthan shows a "re-register passkey" prompt after a domain change. OAuth apps (Google/GitHub) also need the new redirect URI added in their consoles; `manthan doctor` prints the exact URIs.

### 12.2 Sign-up: open and invite, side by side

![14-signup-flow](diagrams/14-signup-flow.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    V["Visitor opens /signup"] --> HAS{"has an invite link?"}
    HAS -- "yes" --> INV{"flag auth.invites.enabled<br/>+ invite valid: not expired, uses left,<br/>email matches if locked"}
    INV -- "valid" --> ACC["create account<br/>role + plan from the invite<br/>e.g. member · invited tier"]
    INV -- "invalid" --> ERR["show reason<br/>expired · used up · wrong email"]
    HAS -- "no" --> MODE{"flag auth.signup.mode"}
    MODE -- "open" --> BOT["anti-abuse checks<br/>CAPTCHA if enabled · per-IP limit<br/>email-domain allow/deny list"]
    MODE -- "approval" --> WAIT["waitlist<br/>admin approves in admin UI"]
    MODE -- "invite_only / closed" --> CLOSED["sign-up closed message<br/>optional: join waitlist"]
    BOT --> VER["verify email<br/>if auth.email_verification.required"]
    VER --> FREE["create account<br/>role: member · plan: free tier"]
    WAIT -- "approved" --> FREE
    ACC & FREE --> WELCOME["welcome · create first API key<br/>· device login for CLI"]
```

</details>


| Flag | Values | Default |
|---|---|---|
| `auth.signup.mode` | `open` · `approval` (waitlist) · `invite_only` · `closed` | `invite_only` while testing |
| `auth.invites.enabled` | bool | `true` |
| `auth.invites.who_can_invite` | `admins` · `members` | `admins` |
| `auth.invites.max_per_user` | int | `5` |
| `auth.invites.default_expiry` | duration | `7d` |
| `auth.signup.email_domains_allow` / `_deny` | lists | empty |
| `auth.signup.captcha` | `off` · `turnstile` · `hcaptcha` | `off` (turn on when open) |
| `auth.email_verification.required` | bool | `true` |
| `plans.open_signup` / `plans.invited` | plan name | `free` / `member` |

Invites: single-use or multi-use links, optional email lock, expiry, role + plan to grant, created and revoked in the admin UI or with `manthan admin invite create --role member --uses 1 --expires 7d`. Every invite and redemption is in the audit log.

**Plans** (`free`, `member`, `admin`, custom) set the quotas: models allowed, requests/minute, tokens/day, max context, concurrent streams, server-side tools allowed.

### 12.3 Feature-flag system ("every setting is a flag")

![15-feature-flags](diagrams/15-feature-flags.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart LR
    subgraph LAYERS["Resolution order: later wins"]
        direction TB
        D["1 · Built-in default<br/>declared in code"]
        F["2 · manthan.toml [flags]"]
        E["3 · Env var<br/>MANTHAN_FLAG_AUTH__SIGNUP__MODE"]
        R["4 · Runtime override<br/>admin UI / API, stored in DB"]
        T["5 · Targeting rules<br/>by org · plan · role · user · % rollout"]
        D --> F --> E --> R --> T
    end
    LAYERS --> EV["Flag evaluator<br/>in-memory, microseconds"]
    EV --> SRV["Server code<br/>gateway · auth · router · tools"]
    EV --> API["GET /v1/flags<br/>client-visible flags,<br/>evaluated for this user"]
    API --> CL["Agent · CLI · editor · web UI"]
    ADM["Admin UI<br/>toggle · see source · history"] --> R
    R -. "change event: in-process watch;<br/>Postgres NOTIFY / Redis pub-sub in a cluster" .-> EV
    R --> AUD[("Audit log<br/>who changed what, old → new")]
```

</details>


**Design:**
- **Declared in code, typed.** Each flag has a key, type (bool, enum, int, duration, string, list, JSON), default, description, allowed scopes, whether clients can see it, and whether it needs a restart. Unknown keys in config are rejected at startup with a clear error, so typos never fail silently.
- **Layered** as in the diagram. Admin UI shows each flag's current value **and where it came from** (default / file / env / override / rule).
- **Hot reload**: most flags change instantly with no restart. The few that can't (e.g. bind address) are marked "restart required" in the UI.
- **Targeting**: turn a feature on for one user, a plan, an org, or a percentage of users (stable hashing, so the same user stays in the same bucket).
- **Kill switches**: `maintenance.enabled`, `models.<id>.enabled`, `tools.code_execution.enabled`, and others can be turned off instantly during an incident.
- **Clients get flags too**: the agent/CLI/editor fetch the flags meant for them at login and refresh in the background, so features (e.g. video input, remote agents) can be enabled per user without new releases.
- **Standard-compatible**: the evaluator implements the **OpenFeature** provider interface (CNCF standard, Rust SDK available), so it can later be swapped for or synced with Unleash, flagd, or GrowthBook without touching feature code.
- **Secrets are never flags.** API keys, OAuth client secrets, and DB passwords stay in env/secret files/Vault.

**Example flag groups:**

| Group | Example flags |
|---|---|
| `auth.*` | `signup.mode`, `invites.*`, `providers.password/passkey/google/github/oidc.enabled`, `mfa.required_for_admins`, `session.access_ttl` |
| `models.*` | `<id>.enabled`, `<id>.plans`, `<id>.max_context`, `aliases.manthan-fast`, `load_mode = always / on_demand` |
| `limits.*` | per plan: `rpm`, `tokens_per_day`, `concurrent_streams`, `max_request_mb` |
| `features.*` | `web_chat_ui`, `vision`, `audio`, `video`, `web_search`, `code_execution`, `mcp_gateway`, `remote_agents`, `batch_api` |
| `agent.*` (pushed to clients) | `default_permission_mode`, `bypass_mode_allowed`, `allowed_mcp_servers`, `compaction.threshold`, `sandbox.network_allowlist` |
| `privacy.*` | `log_prompts` (default off), `retention_days`, `telemetry` (always off unless enabled) |
| `ops.*` | `maintenance.enabled`, `maintenance.message`, `queue.max_depth`, `log_level` |

```toml
# manthan.toml — flags section (values here override built-in defaults;
# the admin UI can override these at runtime)
[flags.auth.signup]
mode = "invite_only"

[flags.auth.invites]
enabled = true
who_can_invite = "admins"
default_expiry = "7d"

[flags.features]
web_chat_ui = true
vision = true
video = false

[[flags.rules]]                 # targeting: turn video on only for admins
flag = "features.video"
when = { role = "admin" }
value = true
```

Admin CLI equivalents: `manthan flags list`, `manthan flags get auth.signup.mode`, `manthan flags set auth.signup.mode open`, `manthan flags explain features.video --user alice@example.com` (shows which layer and rule decided the value).
