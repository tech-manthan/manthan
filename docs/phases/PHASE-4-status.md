# Phase 4 coordination status

Working notes of the Phase 4 coordinator, so any session can resume. Updated at each merge.

## Start
Phase 3 ended with its report (`reports/PHASE-3-report.md`). On 2026-12-28 the user asked for the
work to go on without stopping ("yeah do it and continuosluy develop the whole project", "if phase
3 is done do start the phase 4"). The plan in `PHASE-4-agent-v1.md` says the coordinator expands
each workstream into a task checklist and gets the user's approval first; **this checklist is
approved by that standing instruction**. Questions that only the user can answer are collected in
§ Decisions for the user and do not block the waves.

The contract step (4.0) is done on branch `ws/p4-0-contract`: specs
[app-server.md](../specs/app-server.md), [agent-settings.md](../specs/agent-settings.md),
[agent-extensions.md](../specs/agent-extensions.md), § Agent v1 additions in
[agent-interfaces.md](../specs/agent-interfaces.md), ADR-0022 to ADR-0027, six new crates, the
protocol additions and requests 360–373.

## Rules for every Phase 4 agent
The Phase 1–3 rules apply (`PHASE-1-status.md` … `PHASE-3-status.md`, `CLAUDE.md`), plus:
- **The CLI and the agent are built to a very high standard with a high level of testing** (the
  user's standing requirement). For every item: unit tests for the logic, an integration test
  through `manthan-agent-core` with the scripted provider, and for anything a person sees in the
  terminal a pty end-to-end test (`crates/manthan-cli/tests/e2e.rs` style) plus a snapshot
  (`tests/snapshots`). Error paths are tested, not only the happy path. No `unwrap` on input
  from files, the network or the model. A feature is not done until its docs page exists.
- Build against the contract: `docs/specs/agent-*.md`, `app-server.md` and the crate skeletons.
  Changing a public type or file format of the contract needs a row in `docs/phases/requests.md`.
  Additive protocol changes are allowed through a request and must add a fixture.
- Every new behaviour is off by default behind its `config.toml` switch (and settings key where
  the spec says), listed in the docs site page `cli/settings.md`; server-side policy as `agent.*`
  flags (request 366).
- No plan labels (4.A, request 360, …) in code, comments or user-facing strings.
- Sandbox platforms: only macOS runs locally. Linux sandbox tests (Landlock, seccomp, bubblewrap)
  run in CI and, locally, in a Linux Docker container on the Mac: **allowed for tests only, never
  for model inference**. The Windows sandbox is built and tested in CI only (`cargo check
  --target x86_64-pc-windows-msvc` locally is fine if the target is installed). Mark tests that
  need a platform with `#[cfg(target_os = …)]`, never `#[ignore]` without a reason.
- No real third-party traffic in tests: MCP servers, OAuth servers, hook HTTP endpoints, web
  search, marketplaces and LSP servers are faked or run locally. The official MCP conformance
  servers run in CI.
- Disk is small (about 16 GB free on 2026-12-29): share the main target dir
  (`CARGO_TARGET_DIR` = the main checkout's `target/`), `CARGO_PROFILE_DEV_DEBUG=0`,
  `CARGO_BUILD_JOBS=8`, `CARGO_INCREMENTAL=0`, no release builds; at most 4 agents at once.
- Nothing outward-facing without the user: no publishing SDKs, plugins or marketplaces, no MCP
  OAuth registration against real services, no pushing.

## Plan (at most 4 agents at once)

![PHASE-4-status diagram 1](img/PHASE-4-status-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart LR
    C["4.0 contract<br/>done"] --> W1
    subgraph W1["Wave 1"]
        B["4.B permissions + settings"]
        A["4.A sandbox + auto mode"]
        H["4.H app-server + SDKs"]
        D["4.D hooks, skills, commands, plugins"]
    end
    W1 --> W2
    subgraph W2["Wave 2"]
        MC["4.C MCP"]
        E["4.E subagents + tasks"]
        F["4.F context, memory, checkpoints"]
        G["4.G media"]
    end
    W2 --> W3
    subgraph W3["Wave 3"]
        I["4.I more tools"]
        K["4.K terminal"]
    end
    W3 --> J["Wave 4: 4.J evals + prompts"] --> V["4.V verification + report"]
```

</details>

1. **4.0 contract** → `main` after coordinator review.
2. **Wave 1** (independent leaf crates first): 4.B `crates/manthan-permissions`,
   `crates/manthan-settings`; 4.A `crates/manthan-sandbox`; 4.H `crates/manthan-app-server`,
   `sdk/agent/`; 4.D `crates/manthan-extensibility`. 4.B goes first in review order because
   auto mode (4.A) and hooks (4.D) plug into the engine; 4.A and 4.D build against the
   `PermissionMode::Auto` and settings types already fixed in the contract.
3. **Wave 2**: 4.C `crates/manthan-mcp` (+ `agent-core/src/mcp.rs`); 4.E
   `agent-core/src/subagent/`, `tasks.rs`; 4.F `agent-core/src/{checkpoint/,memory.rs,compact.rs}`,
   `crates/manthan-store`; 4.G `crates/manthan-media` (+ providers image block).
4. **Wave 3**: 4.I `crates/manthan-tools` (new tool modules); 4.K `crates/manthan-cli`.
5. **Wave 4**: 4.J `evals/`, prompts. Then 4.V verifier; stop at `reports/PHASE-4-report.md`.
Reviewer on each merge. A wave starts its next agent as soon as a slot frees up.

## Checklists

Items already built before this phase are ticked with their evidence.

### 4.0 Contract (merged 2026-12-29)
- [x] Specs: `docs/specs/app-server.md`, `agent-settings.md`, `agent-extensions.md`; § Agent v1 additions in `agent-interfaces.md`; ADR-0022–0027.
- [x] Protocol additions (sandbox policy, hooks, checkpoints, questions, tasks, MCP status, images; 10 events, 4 ops) with fixtures and round-trip tests.
- [x] Crate skeletons with public types, traits, fakes behind `test-util` and tests: `manthan-settings`, `manthan-sandbox`, `manthan-mcp`, `manthan-extensibility`, `manthan-media`, `manthan-app-server`.
- [x] `AgentConfig` sections `[sandbox] [mcp] [hooks] [skills] [commands] [plugins] [subagents] [checkpoints] [memory] [media] [app_server]`, all off by default (test `new_capabilities_are_off_by_default`).
- [x] Dependencies pre-approved and `cargo deny check` green (agent-interfaces.md § Dependencies (agent v1)).
- [x] Requests 360–373 for edits outside each owner's paths.

### 4.A Sandbox + auto mode (`crates/manthan-sandbox`; requests 363, 364)
- [x] macOS `Seatbelt`: profile generator per `SandboxPolicy` (deny default, `deny_read`, roots, temp, proxy port only); golden tests of generated profiles; real-run tests.
- [ ] Linux `Bubblewrap`: argument builder, detection (bwrap on `PATH` and user namespaces usable), network bridge to the proxy. *(built; first compiled by the CI `sandbox` job)*
- [ ] Linux `Landlock` + seccomp: hidden `manthan sandbox-exec` re-exec; ABI detection; kernel < 5.13 → `Unavailable`. *(built; first compiled by the CI `sandbox` job)*
- [x] Windows `AppContainer` + restricted token + Job Object via `manthan-os`; CI only.
- [x] `detect(&SandboxConfig)` per OS replacing `Unsupported`; `linux_mechanism`, `fail_closed`.
- [x] Egress proxy (`EgressProxy`): CONNECT and plain HTTP, `DomainAllowList`, refused-host log, body cap `proxy_max_body_bytes`, update without restart; `HTTP(S)_PROXY`/`NO_PROXY` set in the sandboxed env.
- [ ] `bash` tool, hooks and stdio MCP servers start through `Sandbox::wrap`; "blocked by the sandbox" marker → core asks "run outside the sandbox?" (`sandbox.allowUnsandboxedCommands`). *(bash done; core's "run outside the sandbox?" question and hooks/MCP wiring: requests 387, 395)*
- [ ] Auto mode wiring with 4.B (only when the sandbox is available; always-ask list); `sandbox.autoAllowBashIfSandboxed`. *(both sides built; the CLI must report the sandbox to the engine: requests 384, 387)*
- [x] Escape suite per OS (`crates/manthan-sandbox/tests/escape/`) in the CI matrix (macOS, Linux, Windows).
- [ ] `/sandbox` status panel (via 4.K table entry), `manthan doctor` line; docs page `cli/sandbox.md`. *(doctor line and panel text done; the panel itself with the terminal work)*
- Config: `[sandbox]` (exists); flags `agent.sandbox.required`, `agent.sandbox.network_allowlist` (4.B adds).

### 4.B Permission engine v1 + settings (`crates/manthan-permissions`, `crates/manthan-settings`; requests 360, 361, 366)
- [x] Phase 2 engine: deny > ask > allow > mode, tree-sitter-bash parsing, user/project/local files, org deny/ask and bypass flag (Phase 2 report; agent-interfaces.md § Permissions).
- [x] `PermissionMode::Auto` and all matches (request 360).
- [x] Settings hierarchy in `manthan-settings`: managed file per OS, org policy (flags + `GET /v1/agent/policy`), CLI `--settings`, plugin layer; trust filtering; managed locks. Property tests of the merge.
- [x] Loader moved onto `manthan-settings` (request 361); new keys accepted.
- [ ] `PreToolUse` hook decisions in the check order (with 4.D); MCP tool rules `mcp__server__tool`; rules for the new tools (agent-settings.md § Permissions v1). *(engine side done; core still calls `check`: request 379)*
- [x] Audit log `audit.jsonl` (`[permissions] audit`); `/permissions` shows each rule's source and lets the user remove local/user rules.
- [x] `agent.*` server flags and the policy route (request 366).
- Config: `[permissions] audit = true`, `auto_mode = false`.

### 4.C MCP (`crates/manthan-mcp`, `agent-core/src/mcp.rs`)
- [x] Config loading for every scope (managed, local, project with approval, user, plugin), `${VAR}` expansion; `manthan mcp add|remove|list|get` (request 372).
- [x] Client on rmcp: stdio (our process start in the sandbox), streamable HTTP, legacy SSE (own); tools, resources, prompts, elicitation (→ `input_requested`), sampling (off by default, approved per call), roots, progress, cancellation, list-changed.
- [x] OAuth 2.1: metadata discovery, dynamic client registration, PKCE with loopback redirect, token store 0600, refresh; `needs_auth` state.
- [x] MCP tools as agent tools (`mcp__server__tool`), output cap, image results; deferred loading with `tool_search` above `deferred_tools_threshold`.
- [ ] `@server:uri` resources and prompts as slash commands; `/mcp` panel with `McpServerStatus` and sign-in. *(resources and prompts done; the `/mcp` panel waits for the terminal work, request 444)*
- [ ] Server mode `manthan mcp serve` (built-in tools + `run_agent`). *(waits for the terminal work, request 444)*
- [ ] Conformance: the official conformance/inspector servers in CI; GitHub MCP server end to end (exit criterion 3; needs a token from the user, else a recorded fake). *(conformance job `mcp` in CI and the recorded GitHub fake done; the hand-run live GitHub test waits for the user's token)*
- Config: `[mcp]` (exists); flags `agent.mcp.allowed_servers`, `agent.mcp.denied_servers`.

### 4.D Hooks, skills, commands, plugins (`crates/manthan-extensibility`, `agent-core/src/{hooks,skills}.rs`)
- [ ] Hook runner: command (sandboxed, timeout, tree kill) and HTTP (guarded) handlers, matchers, parallel runs, `HookOutcome` combination; all nine events emitted by core; `hook_completed` events; `/hooks` panel. *(done except `SubagentStop` (needs subagents) and hooks inside the sandbox in the CLI: request 395)*
- [x] Skills: discovery in project/user/plugin, listing within budget, `skill` tool, `allowed-tools`.
- [x] Slash commands from `.manthan/commands/**.md`: arguments, `@` files, `` !`cmd` `` lines through permissions, per-turn `model` and `allowed-tools`.
- [x] Output styles (`outputStyle`, `/output-style`, built-ins).
- [x] Plugins: manifest loading, marketplaces (git via the `git` program, URL, directory), install/enable/disable/update/uninstall, Ed25519 signatures with `trusted_keys`, `manthan plugin sign`; a local test marketplace with a plugin whose skill, command, hook and MCP server all work (exit criterion 4).
- Config: `[hooks] [skills] [commands] [plugins]` (exist); flags `agent.hooks.managed_only`, `agent.plugins.allowed_marketplaces`.

### 4.E Subagents and background tasks (`agent-core/src/subagent/`, `tasks.rs`)
- [x] Agent files `.manthan/agents/*.md` (parser exists in `manthan-extensibility::agents`), built-in `general` and `explorer` agents.
- [x] `task` tool: child thread with its own context, the parent's engine and mode (never wider), `max_depth`, `max_steps`; summary returned; `subagent_started/completed` events.
- [x] Parallel runs (`max_parallel`), background runs as `BackgroundTask`, worktree isolation (`git worktree`), agent-to-agent messages (`send_message` to a running background subagent).
- [x] Background shell tasks (`bash` with `run_in_background`), the monitor tool, `Op::KillTask`, `/tasks`.
- [x] Scheduled/recurring tasks while the session is open (`scheduled_tasks`).
- Config: `[subagents]` (exists); flag `agent.subagents.max_parallel`.

### 4.F Context, memory, checkpoints (`agent-core`, `crates/manthan-store`; request 367)
- [x] Auto-compaction at a threshold, `/compact`, `/context` (Phase 2: `agent-core/src/compact.rs`, CLI `/context`).
- [x] Project and user memory files, `/memory` (Phase 2: `manthan-store/src/memory*.rs`).
- [x] Micro-compaction of old tool output; structured summaries; pinned plan/todos; `/compact <instructions>`; per-model thresholds; `PreCompact` hook.
- [x] Checkpoints: shadow git per project under the Manthan home, one per turn (files the turn touched), `checkpoint_created`, `Op::Rewind` with scopes, `keep`, `max_file_bytes`.
- [x] Memory in full: org memory (flag `agent.memory.org_memory`), directory memory (nearest `MANTHAN.md` when a file below is read), auto-memory directory with index (`auto_memory`, `index_max_bytes`), optional semantic recall via the server's embeddings.
- [x] Session title (`Op::SetTitle`, `title_changed`; settles request 147).
- [ ] A 2-hour session eval with repeated compaction (exit criterion 5, with 4.J).
- Config: `[checkpoints] [memory]` (exist).

### 4.G Media (`crates/manthan-media`; request 368)
- [x] Converters: images (resize to limits), PDF (pdfium text + page images, ranges), docx/pptx (zip + quick-xml), xlsx/xls/ods/csv (calamine), notebooks (`.ipynb` cells + outputs), audio (whisper.cpp or the server's transcription), video (ffmpeg keyframes + transcript), URL → markdown (existing `web_fetch`).
- [x] `read`, `@` mentions, pasted images (`UserContent::Image`), MCP image results go through it; `omitted` hints.
- [x] Providers image block (request 368) and the vision fallback (`vision_fallback`, flag `agent.media.vision_model`).
- [x] Tests with small committed sample files of each kind (no copyrighted content).
- Config: `[media]` (exists).

### 4.H App-server and SDKs (`crates/manthan-app-server`, `sdk/agent/`; requests 362, 371)
- [x] Dispatcher over `Agent`: every method in the spec, server requests for approvals and questions, opt-out events, backpressure, `$/cancelRequest`.
- [ ] Transports: stdio, WebSocket (loopback, bearer token file), unix socket / named pipe (owner-only). *(named pipes wait for a `manthan-os` helper: request 377)*
- [x] `manthan app-server` subcommand (`--listen`).
- [x] JSON Schema via schemars (`schema` feature), generator for TypeScript, Kotlin, Python; committed outputs; `just app-server-schema-check` in `just check`; compatibility test against the released schema.
- [x] TypeScript SDK driving a full turn in a test (exit criterion 6); Python SDK; README for Rust use of `manthan-agent-core`.
- [x] Remote attach design note (in the spec; server side in Phase 7).
- Config: `[app_server]` (exists).

### 4.I More tools (`crates/manthan-tools`; request 370)
- [x] Web search provider trait and SearXNG backend (`crates/manthan-tools/src/web_search.rs`, Phase 3); `todo` tool (`todo.rs`).
- [x] `web_search` tool for the agent (provider from config; the server's when Manthan Server offers it). *(server route `POST /v1/agent/web_search` merged 2026-12-30)*
- [x] LSP tool: small client (stdio JSON-RPC), server per language from config, diagnostics, definition, references, rename (as an edit with diff).
- [x] Browser control over CDP (navigate, screenshot, click, type, read text), each navigation domain asks.
- [ ] Notebook edit tool; `ask_user` tool (→ `input_requested`). *(notebook edit done; `ask_user` waits for the core and terminal parts, requests 501 and 502)*
- Config: `[tools] lsp, web_search, browser, notebook_edit, ask_user` (off).

### 4.J Evals and prompt tuning (`evals/`; request 373)
- [x] 22 tasks and the runner; baseline 12/22 with qwen3-4b (Phase 2 report).
- [ ] 100+ tasks: multi-file refactors, tool-heavy, long sessions with compaction, MCP, hooks/skills, media.
- [ ] Prompt and tool-description tuning per model family; pass rate per commit recorded in `evals/baselines/`.
- [ ] Improvement over the Phase 2 baseline on the same model (exit criterion 7).

### 4.K Terminal experience (`crates/manthan-cli`; request 369)
- [x] Suggestions menu, `@` files, Shift+Tab modes, saved history and Ctrl+R, multi-line input, `!` shell mode, `/init`, `/context` (built as terminal polish before this phase; `tui/suggest.rs`, `history.rs`, `shell.rs`).
- [x] `/cost`, `/doctor`, `/export`, `/review`, `/config`, `/bug`, `/copy`, `/diff`, `/status`, `/memory`, `/rename` (`tui/app.rs` `COMMANDS`).
- [x] Inline diffs under edit tool calls (`tui/render.rs`), a status line (`render.rs`).
- [ ] Esc Esc and `/rewind` (with 4.F).
- [ ] `#` adds a line to project memory.
- [ ] Live todo/plan panel; collapsible tool output; syntax highlighting in diffs.
- [ ] Configurable status line (`statusLine` command; model, context, quota, git branch).
- [ ] Paste images and large text as chips; drag in files (with 4.G).
- [ ] Vim mode, keybindings file, themes (light, dark, high contrast), notification when a long turn ends.
- [ ] Output styles in the TUI, `--continue` (last session of this project) and `--resume` for the TUI.
- [ ] Remove the "planned" line from `/help` once each item lands.

### 4.V Verification
- [ ] Capability table §7.1: a test or recorded demo per row; exit criteria 1–7 each with evidence; report `reports/PHASE-4-report.md`.

## Decisions for the user
Answered by the user on 2026-12-29 ("yes do all these and make proper documentations and all"):
1. **GitHub MCP check:** both. The tests use a recorded fake. A separate check runs the real
   `github-mcp-server` (Homebrew, MIT, installed 2026-12-29) with a read-only fine-grained token
   that the user creates and stores in a file. It runs only by hand, never in CI. The token type
   and steps are in [`docs/ops/agent-test-setup.md`](../ops/agent-test-setup.md).
2. **Linux and Windows sandbox tests in CI:** yes. A new CI job `sandbox` runs on Linux (with
   bubblewrap), Windows and macOS, with `MANTHAN_SANDBOX_REQUIRE=1` so a sandbox test cannot pass by
   skipping. The `check` matrix already ran on all three systems.
3. **Media tools on this Mac:** yes. `ffmpeg` 9.0.2 and whisper.cpp 1.9.4 were already installed
   by Homebrew, and the Whisper model `ggml-base.en.bin` is already in `models/`. pdfium
   (pdfium-binaries `chromium/8230`, `pdfium-mac-arm64.tgz`, SHA-256 `ff40366e…4110`) was
   installed in `~/.manthan/lib/pdfium/` on 2026-12-29. Media tests use
   `MANTHAN_TEST_PDFIUM_LIBRARY`, `MANTHAN_TEST_WHISPER_MODEL` and `MANTHAN_TEST_MEDIA_REQUIRE`.
4. **Publishing the SDKs (npm, PyPI) and a public plugin marketplace:** not in this phase unless
   the user asks.

## Progress
| Workstream | Branch | State | Notes |
|---|---|---|---|
| 4.0 contract | `ws/p4-0-contract` | Merged 2026-12-29 | specs, ADRs, crates, requests 360–373; `just check` 1,664 passed |
| 4.A sandbox | `ws/p4-a-sandbox` | Merged 2026-12-29 | 104 sandbox tests; Linux code first compiled in CI |
| 4.B permissions + settings | `ws/p4-b-permissions` | Merged 2026-12-29 | auto mode, settings layers, audit log, policy route |
| 4.C MCP | `ws/p4-c-mcp` | Merged 2026-12-29 | client, OAuth, scopes, `manthan mcp`; sandbox, hook and permission glue (requests 379, 384, 387, 395) |
| 4.D extensibility | `ws/p4-d-extensibility` | Merged 2026-12-29 | hooks, skills, commands, styles, plugins |
| 4.E subagents | `ws/p4-e-subagents` | Merged 2026-12-29 | task tool, parallel and background runs, worktrees, schedule, `/tasks` |
| 4.F context + memory | `ws/p4-f-context` | Merged 2026-12-29 | checkpoints, rewind, titles, org/auto/semantic memory, pinned compaction; the 2-hour eval waits for 4.J |
| 4.G media | `ws/p4-g-media` | Merged 2026-12-29 | images, PDF, office files, sheets, audio; vision fallback |
| 4.H app-server + SDKs | `ws/p4-h-app-server` | Merged 2026-12-29 | TypeScript and Python SDKs; Kotlin types not compiled |
| 4.I tools | `ws/p4-i-tools` | Merged 2026-12-29 | web_search, lsp, lsp_rename, browser, notebook_edit; `ask_user` waits for 4.K |
| 4.J evals | `ws/p4-j-evals` | Building | own llama-server on loopback with the baseline model; never the live server |
| 4.K terminal | `ws/p4-k-terminal` | Building (wave 3) | also the /mcp panel, question prompt, `mcp serve` (requests 444, 502); core question support and rewind before the first turn in `ws/p4-l-core-glue` (484, 501); server web search route and lsp rules in `ws/p4-m-server-search` (503, 504) |
| 4.V verification | — | Waiting | |

## Known problems
- Worktrees that share `target/` overwrite each other's build files: cargo names a workspace crate's output by its path inside the workspace, which is the same in every worktree. Failures such as "can't find crate" (E0463) or a stale `target/debug/manthan` come from that; the coordinator's merge check on `main` is the gate.
- Auto mode stays unavailable in the real CLI until the runtime passes the sandbox to core and reports it to the engine (requests 384, 387).
- `/help` still says MCP, hooks, agents, plugins, rewind and vim mode are planned.
- New duplicate crate versions (sha1/digest 0.10 family from the WebSocket handshake, nix 0.28, miniz_oxide 0.8) are skipped in `deny.toml`; drop the skips when upstreams move.
