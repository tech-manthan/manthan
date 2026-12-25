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
| 2.C | done, merged 23ce94b after an adversarial review (13 bypasses fixed) |
| 2.E | done, merged 87ebda4 after review |
| 2.F | done, merged 241a016 after review; approval and trust prompt fixes F6/F7 merged f2c0d1b (request 119) |
| 2.G | done, merged 7dff12c; `just eval` 07e7d2b (request 112); baseline 2ed0f8d: 12/22 for qwen3-4b |
| Report | `reports/PHASE-2-report.md` written 2026-12-25 on `ws/p2-report` with demos against the live server: criteria 1, 2, 3 (fork engine-only), 4 and 6 met, 5 skipped (no key). Criterion 7: **approved by the user 2026-12-25** |

Also merged while Phase 2 ran (user requests, not in the plan): React web UI milestones 1 and 2, sign-up that hides existing accounts (request 10), the documentation site, production email, the product website, the server front page, the logo files.

## Build note
A shared `CARGO_TARGET_DIR` across worktrees is unsafe: cargo gives each worktree's crate the same artifact name, so a test can link another worktree's build. Each worktree has its own target dir; the coordinator checks merges in `main`'s own `target/`.
