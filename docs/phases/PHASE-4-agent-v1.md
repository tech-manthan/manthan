# Phase 4 — Manthan Agent v1 (Claude Code-class)

**Goal:** bring the agent to full parity with the capability checklist in ARCHITECTURE-PLAN §7.1, §10, and §11: OS sandbox and auto mode, full MCP, hooks, skills, plugins, subagents, full context and memory management, images/PDF/office/audio/video input, and the app-server protocol that every editor surface will use.

**Entry criteria:** Phase 2 done.
**Read first:** ARCHITECTURE-PLAN §2.2, §7.1, §7.3, §10, §11.
**Detail level:** coordinator expands each workstream into a task checklist at phase start and gets user approval.

---

![PHASE-4-agent-v1 diagram 1](img/PHASE-4-agent-v1-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart TB
    K["4.0 Contract step<br/>app-server protocol schema · hook event types · skill/plugin manifest formats"] --> A & B & C & D & E & F & G & H
    A["4.A Sandbox + auto mode"]
    B["4.B Full permission engine + settings hierarchy"]
    C["4.C MCP client + server"]
    D["4.D Hooks, skills, commands, plugins"]
    E["4.E Subagents + worktrees + background tasks"]
    F["4.F Context + memory (full)"]
    G["4.G Multimodal input"]
    H["4.H App-server protocol + SDKs"]
    A & B & C & D & E & F & G & H --> I["4.I More tools: LSP, web search, browser, monitor"]
    I --> J["4.J Evals + prompt tuning"]
    J --> V["4.V Verification"]
```

</details>

### 4.A Sandbox + auto mode — new crate `manthan-sandbox`
- macOS Seatbelt profiles, Linux Landlock + seccomp (bubblewrap where available), Windows AppContainer / restricted token.
- File writes limited to the project (+ temp); network through a local egress proxy with a domain allow-list.
- Auto mode (§11.3): runs inside the sandbox without asking, still asks for outward-facing/destructive actions and anything the sandbox blocks.
- Escape-attempt test suite per OS (CI matrix).

### 4.B Full permission engine + settings — `manthan-permissions`, new `manthan-settings`
- Exactly §11: org policy (pulled from Manthan Server `/admin/policy`) > deny > allow > mode; audit of every decision.
- Settings hierarchy: managed policy > CLI flags > local > project > user; `/permissions` view showing each rule's source.

### 4.C MCP — new crate `manthan-mcp`
- Client: stdio, streamable HTTP, legacy SSE; OAuth 2.1 with dynamic client registration; tools, resources, prompts (as slash commands), elicitation, sampling, roots, progress, cancellation, list-changed.
- Deferred tool loading (tool search) when many tools are connected.
- Scopes: user, project (`.manthan/mcp.json`), org-managed.
- Server mode: expose Manthan Agent as an MCP server.
- Conformance tests against the official MCP test servers / inspector.

### 4.D Hooks, skills, commands, plugins — new crate `manthan-extensibility`
- Hooks for all events in §7.1 (SessionStart, UserPromptSubmit, PreToolUse, PostToolUse, Notification, Stop, SubagentStop, PreCompact, SessionEnd): command or HTTP, can block/modify/add context, timeouts.
- Skills: `SKILL.md` folders, progressive disclosure (name + description in context, body on use), bundled scripts.
- Slash commands from `.manthan/commands/*.md`, MCP prompts, plugins.
- Plugins: manifest bundling skills/commands/agents/hooks/MCP servers/output styles; marketplaces (git or URL index); install/enable/disable/update; signature check.

### 4.E Subagents — `manthan-agent-core` (subagent module)
- Custom agents in `.manthan/agents/*.md` (prompt, allowed tools, model).
- Parallel and background runs, git-worktree isolation option, results returned as summaries, agent-to-agent messages.
- Background shell tasks + monitor tool; scheduled/recurring tasks.

### 4.F Context + memory (full) — `manthan-agent-core`, `manthan-store`
- §10.2 in full: micro-compaction, auto-compaction with structured summaries, pinned plan/todos, `/compact <instructions>`, per-model thresholds.
- Checkpoints: shadow-git snapshot per turn; `/rewind` restores files and conversation.
- §10.3 in full: org/user/project/directory memory, auto-memory directory with index, optional semantic recall via `manthan-embed`.

### 4.G Multimodal input — new crate `manthan-media`
- §10.4 pipeline: images (resize), PDF (pdfium text + page render), docx/pptx/xlsx/csv, notebooks, audio (whisper.cpp), video (ffmpeg keyframes + transcript), URL → markdown.
- Vision fallback: text-only model → `manthan-vision` describes/OCRs → text.

### 4.H App-server protocol + SDKs — new crate `manthan-app-server`, `sdk/`
- JSON-RPC 2.0 over stdio / WebSocket / unix socket; threads, turns, items, approvals, streaming notifications (maps 1:1 from `manthan-agent-protocol`).
- Schema exported to JSON Schema + TypeScript + Kotlin (generated, versioned, compatibility tests).
- SDKs: TypeScript and Python (thin clients over the protocol), Rust (direct crate).
- Remote attach: a session can be moved between local and server (teleport) — design here, server side in Phase 7.

### 4.I More tools
- LSP tool (diagnostics, definition, references, rename) via a small LSP client; web search (configurable provider; server-side when Manthan Server offers it); browser control over CDP; notebook edit; ask-user tool.

### 4.J Evals + prompt tuning
- Extend `evals/` to 100+ tasks including multi-file refactors, tool-heavy tasks, long sessions that need compaction, MCP tasks.
- Tune system prompt and tool descriptions per model family; track pass rate per commit.

### 4.K Terminal experience — `manthan-cli` (TUI)
The everyday feel of the terminal app, matched to the best coding agents (user request, 2026-12-25). Each item is behind a flag. The first batch (suggestions menu, `@` files, Shift+Tab, saved history and Ctrl+R, multi-line input, `!` shell mode, `/init`, `/context`) is built ahead of this phase as terminal polish; the rest lands here:
- Esc Esc to rewind to an earlier message (uses the 4.F checkpoints); `/rewind`.
- `#` to add a line to project memory from the prompt.
- Live todo/plan panel; collapsible tool output; diffs with syntax highlighting for every edit.
- Configurable status line (model, context used, quota left, git branch).
- Paste images and large text (collapsed to a chip); drag in files (4.G).
- `/cost` (usage against the plan's quota), `/doctor`, `/export`, `/review`, `/config`, `/bug`.
- Vim mode, a keybindings file, themes (light/dark/high-contrast), a notification when a long turn finishes.
- Output styles (concise, explanatory) and a `--continue` shortcut for the last session.

## Exit criteria
1. Capability table §7.1: every row demonstrably works (a test or a recorded demo per row).
2. Sandbox escape suite passes on macOS, Linux, Windows.
3. MCP conformance tests pass; GitHub MCP server usable end to end.
4. A plugin from a local marketplace installs and its skill, command, hook, and MCP server all work.
5. A 2-hour session with repeated compaction stays coherent (eval task).
6. App-server protocol schema published in `docs/specs/app-server.md`; TypeScript SDK drives a full turn.
7. Eval pass rate improved over the Phase 2 baseline on the same model; report written.
