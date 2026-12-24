# Phase 2 — Manthan Agent + CLI MVP

**Goal:** a `manthan` command-line coding agent you can use every day: it reads, searches, edits code and runs commands in a project, **asks permission** before changing anything, keeps sessions, and talks to Manthan Server (local models) or, optionally, Anthropic/OpenAI. The engine is a headless library, so later surfaces (VS Code, editor, ACP) reuse it unchanged.

**Entry criteria:** Phase 1 done (server reachable, device login works).
**Read first:** ARCHITECTURE-PLAN §0, §2.2, §7.1, §10.2–10.3, §11.
**Out of scope:** OS sandbox, MCP, hooks, skills, plugins, subagents, multimodal, app-server protocol, compaction beyond the basic version (all Phase 4).

---

## New crates

```
crates/
  manthan-agent-protocol  events/items/turns types (serde); later the app-server and ACP map onto these
  manthan-providers       ModelProvider trait: Manthan Server, Anthropic, OpenAI, any OpenAI-compatible; streaming + tool calls
  manthan-tools           Tool trait + built-in tools
  manthan-permissions     rule engine + modes (basic version of §11)
  manthan-agent-core      the loop, context assembly, token meter, session state
  manthan-store           sessions in SQLite + JSONL transcripts
  manthan-cli             the `manthan` binary: TUI (ratatui), `manthan exec`, `manthan login`
evals/                    task suite + runner
```

## Workstreams

![PHASE-2-agent-cli-mvp diagram 1](img/PHASE-2-agent-cli-mvp-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    K["2.0 Contract step<br/>protocol types · Tool trait · Provider trait · PermissionDecision"] --> A & B & C & D & E
    A["2.A Providers"]
    B["2.B Tools"]
    C["2.C Permissions"]
    D["2.D Store + memory files"]
    E["2.E Agent loop + context"]
    A & B & C & D & E --> F["2.F CLI / TUI + exec + login"]
    E --> G["2.G Evals"]
    F & G --> V["2.V Verification"]
```

</details>

### 2.0 Contract step — coordinator
- [x] `manthan-agent-protocol`: `Thread`, `Turn`, `Item` (user message, assistant text, reasoning, tool call, tool result, approval request/decision, error), streaming `Event`s. Modelled after Codex's app-server thread/turn/item model so the Phase 4 JSON-RPC protocol is a thin mapping. (047c9fd; spec `docs/specs/agent-interfaces.md` d7a9232)
- [x] Traits: `ModelProvider` (stream chat with tools; count tokens; capabilities: context size, vision, tool calling), `Tool` (name, JSON schema, read-only?, `permission_target()`, `run(ctx) -> ToolResult`), `PermissionEngine` (`check(call) -> Allow | Ask(prompt) | Deny(reason)`), `ApprovalUi` (async ask, implemented by the CLI now and by other clients later). Plus store and core traits, fakes behind `test-util`, pre-approved dependencies (a44cb1d), ADR-0018 (444ea09). Open questions: requests 91–95.

### 2.A Providers — owns `crates/manthan-providers`
- [x] Manthan Server provider (OpenAI format, uses the device-login token), Anthropic Messages provider, OpenAI provider, generic OpenAI-compatible provider. (4f7b030; `build()` + `Credentials`/`TokenSource`; exact Manthan token counts wait for a `/v1/tokenize` route, request 99)
- [x] Normalise tool calls, stop reasons, usage, errors across providers. Retries with backoff on 429/5xx (respect `Retry-After`). (4f7b030, tests 301f95e; limits in `[providers.<name>]`, request 100)
- [x] Prompt-caching hints: Anthropic `cache_control` breakpoints; for llama.cpp/vLLM keep the prefix stable (2.E) so the prefix cache hits. (4f7b030: breakpoints at the request's `CachePoint`s, at most four, `prompt_cache` setting; the OpenAI-format mapping is deterministic, prefix stability itself is 2.E's)
- [x] Recorded-response tests (fixtures), plus a live test against the Phase 1 server with the tiny model. (301f95e: `tests/adapters.rs` over a mock server; 5e6dd26: `tests/live_manthan_server.rs`, skipped without `MANTHAN_TEST_TINY_MODEL`)

### 2.B Tools — owns `crates/manthan-tools`
- [x] `read` (line window with offset/limit, line numbers, binary detection), `write`, `edit` (exact-string replace, must be unique unless `replace_all`, clear errors the model can act on), `glob`, `grep` (ripgrep libraries: `grep-searcher`, `ignore`), `bash` (persistent shell in a PTY via `portable-pty`, timeout, output capture), `web_fetch` (HTML → markdown, size cap), `todo` (plan list). (e935bbe, 23a9e1a, af0f802; `bash` needs a POSIX shell, on Windows a configured one, request 103/98 for spec and core follow-ups)
- [x] Output discipline: large outputs saved to a temp file; the model gets head + tail + "N lines omitted, read with handle X". (e935bbe: `output::finish`, spill files owner-only under `spill_dir`, `read` takes the handle)
- [x] Each tool declares read-only vs mutating and its permission target (path, command, domain). (e935bbe; `builtin_has_every_tool_with_its_kind` and per-tool target tests)
- [x] Golden tests per tool, including tricky edit cases (CRLF, tabs, unicode, non-unique match). (23a9e1a: `crates/manthan-tools/tests/golden/`, plus empty file, missing file, binary, invalid UTF-8, changed since read)
- Review fixes (2.B review): bash kills the whole process tree on timeout/cancel and reaps the shell, reports its real cwd (`pwd -P`), drops secret variables (`tools.bash_env_remove`), removes aliases before every command, writes owner-only scripts (359eb3a, a171690); symlink-resolved permission targets, atomic writes keeping the file mode, FIFOs refused, spill handles never follow symlinks (43caaba); grep/glob skip sensitive files (e13a942); web_fetch refuses names resolving to private addresses and URLs with credentials (334232c); overlapping edit matches are not unique (d7968fc); read caps the memory of one huge line (3ae5adf). Follow-ups: request 105.

### 2.C Permissions — owns `crates/manthan-permissions`
- [x] Modes: `plan`, `default`, `accept-edits`, `bypass` (bypass refused unless `MANTHAN_CLI_ALLOW_BYPASS=1`, request 91, and the server flag allows it; auto mode needs the sandbox, so it comes in Phase 4). (dd7c62b, e946d27)
- [x] Rules: allow/ask/deny with patterns `Bash(npm test:*)`, `Edit(src/**)`, `Read(./.env)`, `WebFetch(domain:x)`; deny beats allow; user + project + local settings files (`~/.manthan/settings.json`, `.manthan/settings.json`, `.manthan/settings.local.json`), Manthan home from `MANTHAN_CLI_HOME`. (dd7c62b, e946d27)
- [x] Shell command parsing with `tree-sitter-bash`: each sub-command of `a && b | c`, `;`, `$(...)`, backticks, subshells, groups and control flow checked separately; redirections are writes; `cd` outside the project noticed; wrappers (`env`, `sudo`, `xargs`, `sh -c`, `eval`, `nohup`, `timeout`, `command`, `exec`, `find -exec`, ...) unwrapped; anything not understood asks. (dd7c62b, e946d27)
- [x] Default sensitive-path denies (`.env*`, `~/.ssh`, keys, keychains, credential files); only an allow rule naming the exact path overrides one. (dd7c62b, e946d27)
- [x] Approval answers: once / session / always-in-project (writes rule to `ALWAYS_ALLOW_LAYER`, request 93 open) / deny with note / edit-then-allow. (dd7c62b, e946d27)
- [x] Table-driven tests: over a thousand command/rule/mode combinations, adversarial for exit criterion 2 (`tests/engine.rs`). (e946d27) Open follow-ups: requests 108 (spec notes), 109 (persistent-shell state, recursive searches).
- [x] Review (adversarial): 13 bypasses fixed, each with table rows that failed before (6a8418a..c6adc1c); project-settings trust is request 106 (user decision), spec notes request 107.

### 2.D Store + memory files — owns `crates/manthan-store`
- [x] Sessions table + JSONL transcript per session under `~/.manthan/projects/<repo-hash>/sessions/`. (8f984bb, tests f0074cd: owner-only files, torn last line skipped and repaired, concurrent appends)
- [x] Resume, list, fork, search (SQLite FTS5). (8f984bb, tests f0074cd; requests 96–98)
- [x] Memory loading: `~/.manthan/AGENTS.md`, `<repo>/AGENTS.md` (+ `CLAUDE.md` for compatibility), `@path` imports with cycle protection; directory-level `AGENTS.md` loaded when the agent first touches that directory. (8f984bb, tests f0074cd: cycles, depth, size, allowed roots)
- Review fixes: transcript file locks and per-append tail repair (fa6339a), concurrent first open of `sessions.db` (d7d68b9, ac20396), NUL in search queries (a194ff4), no `.env*`/key-directory imports (afa74c4), bounded memory reads (33e36c7).

### 2.E Agent loop + context — owns `crates/manthan-agent-core`
- [x] Loop per ARCHITECTURE-PLAN §2.2: assemble context → stream → tool calls (read-only tools in parallel, mutating ones in order) → permission → run → append → repeat until stop. (a99a567, tests df05f5c, end to end with the real tools and store 1825b6b)
- [x] Interrupt (Esc) cancels the stream and running tool cleanly; user can send a message mid-turn (queued for the next step). (a99a567, tests df05f5c: mid-stream, mid-tool, queued message)
- [x] Context order with a **stable prefix** (system prompt, tool schemas, memory) for cache hits. (a99a567 `context.rs`; prefix tests in df05f5c)
- [x] Token meter using the provider's token count (Manthan Server `/tokenize`), per-model limits from capabilities. (a99a567; exact Manthan counts wait for request 99, an estimate until then)
- [x] Basic compaction: when > 85 %, summarise older turns into a structured summary (goal, decisions, files changed, todos); keep the full transcript in the store. (a99a567, plus micro-compaction above 60 %, `/compact`, `/clear`; tests df05f5c)
- [x] System prompt and tool descriptions live in versioned files (`crates/manthan-agent-core/prompts/`), tuned against evals, not ad hoc. (ab05a00: `prompts/v1/`; tuning against evals is 2.G's baseline)
- Also: resume and fork through the store, a fork cut mid-turn closed as interrupted (a99a567, tests df05f5c); requests 97, 101, 104 handled, request 110 filed.
- [x] Wired against the real permission engine: deny rule blocks bash, ask in default mode goes through `ApprovalUi`, plan mode refuses edits and commands, secret `@path` mentions (direct and through a symlink) not attached (2dc152d).
- Review fixes (2.E review): compaction never cuts between a step's calls and their results (d756a93); mentions read only regular files, up to the cap (f180506); an interrupted approval in a parallel read batch answers every call of the batch, `Op::Approve` is accepted as soon as the approval item is shown, repeated or empty provider call ids are made unique, `shutdown` waits for just-submitted work (92c1f59). Follow-up: request 111 (mention attachments lost on resume).

### 2.F CLI / TUI — owns `crates/manthan-cli`
- [x] `manthan` interactive TUI (ratatui + crossterm): streaming markdown, diff view for edits, approval prompt (shows command/diff/URL), mode switch (Shift+Tab), token meter, Esc to interrupt, `/` commands (`/help`, `/clear`, `/compact`, `/mode`, `/model`, `/permissions`, `/resume`). (05d7dea; tests f979213 on `TestBackend`: approval/diff/URL rendering, keys, the whole loop with an approved edit, Esc interrupting a running command, the trust prompt)
- [x] `manthan exec "<task>" --output json|stream-json` for scripts/CI (non-interactive: approvals from flags/rules only). (05d7dea; f979213: the binary end to end against a mock OpenAI-compatible server, `stream-json`, `json`, ask → deny with a note, `--allow`)
- [x] `manthan login` (device flow against Manthan Server), `manthan logout`, `manthan status`, provider/model config in `~/.manthan/config.toml`. (05d7dea; f979213: device flow with pending/slow_down/denied/expired over a mock server, refresh, logout; config layers file → `MANTHAN_CLI_*` → flags. Provisional: "always allow" to `settings.local.json` (request 115), trust prompt (request 116))
- [x] Startup < 100 ms to first frame (measure). (`manthan --exit-after-first-frame` in a pseudo-terminal on the M4: 0.4 ms in process, about 7 ms wall clock with exec and teardown, release build, warm; 1.1 ms in process for a debug build. The agent is built after the first frame)
- [x] Fetch client-visible flags from the server at login (§12.3). (05d7dea: `GET /v1/flags` at login, cached in `flags.json`, refreshed in the background at startup when older than `server.flags_refresh_secs`; `agent.*` flags become org policy when the server has them, request 92). Requests 114–118 filed

### 2.G Evals — owns `evals/`
- [x] 20+ small, self-contained tasks in sample repos (fix a failing test, rename a function across files, add a CLI flag, find and explain a bug), each with an automatic checker. (ef6ad0c: 22 tasks in Rust, Python, JavaScript and shell, each with `solution/` and `bad/` variants; a9b26ae: `tests/checkers.rs` checks every checker against them)
- [x] Runner: `just eval --model <id>` → pass rate, tokens, time, tool-call errors; results saved as JSON + markdown table. (7b8fd2e, a9b26ae, 431bb70: `manthan-eval` drives `manthan-agent-core` with the real tools, permissions and stores; results in `evals/results/<run id>/`; verified end to end against a scripted local endpoint, `tests/mock_run.rs`. `just eval` and workspace membership are request 112; `evals/run.sh` meanwhile)
- [ ] Baseline run with the Phase 0 main model; save as `evals/baselines/<date>-<model>.md`. (coordinator, against the live server: command in `evals/README.md` § Running the baseline)

---

## Exit criteria
1. On the Mac, `manthan` (logged in to Manthan Server) fixes a seeded bug in a sample repo end to end with the local model: it reads, edits, runs tests, and asks permission for the edit and the command.
2. Deny rules can't be bypassed by command chaining (tests).
3. Interrupt, resume, and fork work.
4. `manthan exec --output stream-json` works in a script.
5. Same task works with the Anthropic/OpenAI provider (if the user supplies a key; otherwise skipped and noted).
6. Eval baseline recorded.
7. User has tried it and approved.
