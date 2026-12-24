# Phase 2 coordination status

Working notes of the Phase 2 coordinator, so any session can resume. Updated at each merge.

## Start
The user asked on 2026-12-24 for Phase 2 to start once Phase 1 was merged and green, without waiting for the Phase 1 report's approval (`reports/PHASE-1-report.md` is still waiting for it).

## Rules for every Phase 2 agent
The Phase 1 rules apply (see `PHASE-1-status.md`), plus:
- Contract: `docs/specs/agent-interfaces.md` and ADR-0018. The stub crates are the contract in code.
- Build with the shared target dir `.worktrees/.target-p2`, `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_BUILD_JOBS=8`: the disk is small. Agents share it, so a build may wait for the lock.
- Pre-approved dependencies sit in each crate's `reserved_deps` module; delete a line once the dependency is really used. New dependencies: request them.
- No hard-coded provider URLs or model ids (request 94).

## Plan (at most 4 agents at once)
1. 2.0 contract → `main`.
2. 2.A providers, 2.B tools, 2.C permissions, 2.D store.
3. 2.E agent loop as a slot frees, then 2.F CLI and 2.G evals.
4. Reviewer on each merge; verifier for 2.V; stop at `reports/PHASE-2-report.md` for approval.

## Progress
| Step | State |
|---|---|
| 2.0 | done, merged 4000e33: seven crates, protocol types with fixtures, traits and fakes, spec `agent-interfaces.md`, ADR-0018, pre-approved dependencies. Requests 91–95 answered provisionally (93 waits for the user) |
| 2.D | done, merged 62bfbf5 after review (H1, H2, M1–M4 fixed: transcript locking and torn-tail repair before every append, concurrent sessions.db creation, no secret imports into memory, bounded reads) |
| 2.A | done, merged after review (M1, M2 and five Lows fixed: Retry-After overflow, parallel tool calls sharing index 0, credential echo redaction). Rows renumbered to 99–101 |
| 2.B | done, merged after review (H1, H2, M1–M7 fixed: whole process tree killed on timeout, symlink targets named, shell env without secrets, aliases off, sensitive files skipped by grep/glob, atomic writes, web_fetch refuses private addresses). Rows renumbered to 102–105 |
| 2.C | in review on `ws/p2-c-permissions` |
| 2.E | started from main after the 2.B merge (`ws/p2-e-core`) |

## Build note
A shared `CARGO_TARGET_DIR` across worktrees is unsafe: cargo gives each worktree's crate the same artifact name, so a test can link another worktree's build. Each worktree has its own target dir; the coordinator checks merges in `main`'s own `target/`.
