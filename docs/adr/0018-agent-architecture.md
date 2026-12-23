# ADR-0018: Agent architecture: headless core behind traits, Codex-shaped protocol

- **Status:** Accepted
- **Date:** 2026-12-24
- **Deciders:** coordinator (Phase 2.0 contract step), within ARCHITECTURE-PLAN §0, §2.2, §10, §11

## Context

Phase 2 builds the `manthan` coding agent with seven workstreams in parallel (providers, tools,
permissions, store, core, CLI, evals). Later surfaces (app-server, ACP, VS Code, the editor) must
reuse the same engine unchanged (§0). The plan fixes the shape but leaves open: the wire model,
how the parts meet, how shell commands are parsed for permission checks, where sessions live,
and whether to use third-party LLM client SDKs.

## Decision

- **Headless engine behind traits.** `manthan-agent-core` owns the loop and depends only on the
  traits `ModelProvider`, `Tool`, `PermissionEngine`, `ApprovalUi`, `SessionStore`,
  `TranscriptStore`, `MemoryLoader`, injected as `Arc<dyn …>` (`AgentDeps`). Clients see only
  `Agent`/`ThreadHandle`: they submit `Op`s and read `EventEnvelope`s. Each trait has an
  in-memory fake behind `test-util`.
- **Protocol shaped like Codex's app-server** (thread → turn → item, item started/delta/
  completed events, approvals as requests), in a leaf crate `manthan-agent-protocol` that depends
  only on `manthan-protocol` (ids, time). Phase 4's JSON-RPC server and Phase 5's ACP adapter are
  mappings (`docs/specs/agent-interfaces.md` § Codex mapping). Tool calls stay generic items;
  the mapping derives `commandExecution`/`fileChange` from the tool name.
- **Own provider layer** on `reqwest` with normalised events, no vendor SDKs: one retry and error
  model, no SDK licence or version churn, and the Manthan Server is just another provider.
- **Permission checks in core, before every tool run**, against a `PermissionTarget` the tool
  computes from its input; shell commands parsed with **tree-sitter-bash** so each sub-command is
  checked (as Codex does). Unparseable commands ask.
- **Sessions**: append-only JSONL transcript per session is the source of truth; SQLite (sqlx,
  bundled, FTS5) is a rebuildable index for list/search. No second SQLite binding.
- **Files**: `~/.manthan/config.toml` (TOML, `AgentConfig`, `MANTHAN_CLI_*` env overrides) and
  layered `settings.json` (user / project / local, §11.5). No built-in endpoints or model ids.

## Consequences

- Workstreams build against fakes from day one; integration happens in 2.E/2.F.
- Generic tool items mean Phase 4 must keep a table of which tool maps to which Codex item type.
- tree-sitter compiles C (two build scripts in `deny.toml`); its grammar is broader than a lexer
  and handles quoting, subshells and substitutions correctly.
- The transcript format is a contract from now on; changes need a reader for old lines.

## Alternatives considered

- **One crate for the whole agent:** simpler, but seven agents editing one crate collide, and
  surfaces could not depend on the engine without the TUI.
- **ACP or MCP types as the internal model:** ACP is editor-facing and lacks turn/item identity;
  mapping outward from a Codex-like model is easier than the reverse.
- **A shell lexer (`shlex`) or `brush-parser`:** `shlex` does not see operators; `brush-parser`
  is younger and less used than tree-sitter-bash.
- **`rusqlite`:** a second `libsqlite3-sys` conflicts with sqlx's `links = "sqlite3"`.
