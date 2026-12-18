# Manthan — Phase Plan and Multi-Agent Working Rules

Source of truth for *what* to build: [`ARCHITECTURE-PLAN.md`](../../ARCHITECTURE-PLAN.md).
These phase documents say *in what order*, *split into which parallel workstreams*, and *how we know a phase is done*.

| Phase | Document | Outcome |
|---|---|---|
| 0 | [PHASE-0-foundation.md](PHASE-0-foundation.md) | Repo, toolchain, CI, specs/contracts, ADRs, local model setup. No product features |
| 1 | [PHASE-1-server-mvp.md](PHASE-1-server-mvp.md) | Manthan Server on the Mac: OpenAI-compatible streaming, accounts, invites, API keys, flags, public via Tailscale |
| 2 | [PHASE-2-agent-cli-mvp.md](PHASE-2-agent-cli-mvp.md) | `manthan` CLI agent: loop, core tools, permissions, sessions, talks to Manthan Server |
| 3 | [PHASE-3-server-v1.md](PHASE-3-server-v1.md) | All logins, orgs/RBAC/plans, vLLM, cluster mode, Docker/Helm, web chat UI, public-launch readiness |
| 4 | [PHASE-4-agent-v1.md](PHASE-4-agent-v1.md) | Claude Code-class agent: sandbox, MCP, hooks, skills, plugins, subagents, multimodal, app-server protocol |
| 5 | [PHASE-5-extensions-acp.md](PHASE-5-extensions-acp.md) | VS Code extension, ACP adapter (Zed, JetBrains, Neovim) |
| 6 | [PHASE-6-editor.md](PHASE-6-editor.md) | Manthan Editor (rscode fork) with native agent panel; signed releases |
| 7 | [PHASE-7-platform-scale.md](PHASE-7-platform-scale.md) | MCP gateway, skills registry, remote agents, server tools, scale-out |

![Phase dependencies](img/README-1.png)

<details><summary>Mermaid source</summary>

```mermaid
flowchart LR
    P0["Phase 0<br/>Foundation"] --> P1["Phase 1<br/>Server MVP"]
    P1 --> P2["Phase 2<br/>Agent + CLI MVP"]
    P1 --> P3["Phase 3<br/>Server v1"]
    P2 --> P4["Phase 4<br/>Agent v1"]
    P4 --> P5["Phase 5<br/>Extensions + ACP"]
    P4 --> P6["Phase 6<br/>Manthan Editor"]
    P3 --> P7["Phase 7<br/>Platform + scale"]
    P4 --> P7
```

</details>

Phases 2 and 3 can run at the same time once Phase 1 is done. Phases 5 and 6 can run at the same time once Phase 4 is done.

---

## How a session should run a phase with multiple agents

### 1. Before starting
1. Read `CLAUDE.md`, `ARCHITECTURE-PLAN.md` (the sections the phase doc lists), and the phase doc.
2. Check the phase's **entry criteria**. If an earlier phase's exit criteria are not met, stop and report.
3. Read `docs/specs/` and `docs/adr/`. Contracts there are binding; changing one needs an ADR update and the user's approval.

### 2. Contracts first, then fan out
- Every phase begins with a short **contract step** done by one agent (the coordinator): shared types, traits, DB migrations, API shapes. It's merged to `main` before parallel work starts.
- After that, each workstream builds against the contracts, using **mocks/fakes** for the parts other workstreams own. Nobody waits for another workstream to finish.

### 3. Ownership: one workstream, one set of paths
- Each workstream in a phase doc lists the **crates/directories it owns**. An agent edits only its own paths.
- Need a change in someone else's path (or in a contract)? Write it in `docs/phases/requests.md` (who, what, why) and tell the coordinator. The coordinator makes or approves the change.
- Shared files (`Cargo.toml` workspace members, `Cargo.lock`, CI config) are edited only by the coordinator.

### 4. Isolation and integration
- One **git worktree + branch per workstream**: `ws/<phase>-<letter>-<slug>`, e.g. `ws/p1-c-auth`.
- Small, reviewable commits. Rebase on `main` at least daily; merge to `main` when the workstream's own tests pass and `just check` is green.
- The coordinator runs the **integration checklist** of the phase after each merge wave.

### 5. Definition of done (every task)
- Tests first where practical (unit tests in the crate, integration tests in `tests/`).
- `just check` passes: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo deny check`.
- Public items documented; module header says what the module is for.
- Spec/doc updated if behaviour changed. New behaviour is **behind a feature flag** (see ARCHITECTURE-PLAN §12.3).
- The phase doc's checklist item is ticked with the commit hash.
- **Verify before claiming done**: run the command, read the output. Report failures as failures.

### 6. Hard rules
- No secrets in git (use `.env`, ignored). No hard-coded domains, ports, or model names: config or flags only.
- Dependencies must be permissively licensed (MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0 allowed); `cargo deny` enforces it.
- No `unsafe` outside crates that list it in their README (OS glue only).
- The UI/async runtime never blocks: blocking work goes to `spawn_blocking` or a thread.
- Diagrams: write Mermaid, then run `python3 scripts/render_diagrams.py <file.md>` so a rendered PNG sits above the source (the user's viewer doesn't render Mermaid).
- Ask the user before anything outward-facing: pushing to a remote, publishing, exposing the server publicly, sending emails to real addresses.

### 7. Suggested agent roles
| Role | Does |
|---|---|
| **Coordinator** (the main session) | Contract step, assigns workstreams, owns shared files, merges, runs integration checklist, reports to the user |
| **Workstream agents** (one per workstream, in parallel) | Build their workstream in their worktree against the contracts |
| **Reviewer agent** | Reviews each merge for bugs, security, contract drift |
| **Verifier agent** | Runs the phase's exit criteria end to end and writes the phase report |

### 8. End of phase
The verifier writes `docs/phases/reports/PHASE-N-report.md`: exit criteria with evidence (commands + output), known gaps, follow-ups moved to the next phase. The user approves before the next phase starts.
