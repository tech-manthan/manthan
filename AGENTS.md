# AGENTS.md

Instructions for coding agents other than Claude Code (Codex, Gemini CLI, Cursor, Aider, ...).

**The full project instructions live in [`CLAUDE.md`](CLAUDE.md). Read it first; it is the single source of truth.** This file only repeats the essentials so they are not missed. If the two ever disagree, `CLAUDE.md` wins.

## Read order
1. `CLAUDE.md`: what Manthan is, current state, fixed decisions, commands, rules.
2. `docs/phases/README.md`: multi-agent working rules (contracts first, path ownership, worktrees, definition of done).
3. `CONTRIBUTING.md`: branch names, Conventional Commits, worktree workflow, change requests.
4. Your phase doc `docs/phases/PHASE-N-*.md`, then `ARCHITECTURE-PLAN.md` sections it references, `docs/specs/` (binding) and `docs/adr/`.

## Essentials
- Work in your own worktree under `.worktrees/` on branch `ws/p<N>-<letter>-<slug>`. Edit only the paths your workstream owns; request anything else in `docs/phases/requests.md`. Only the coordinator merges to `main`.
- `just check` (fmt, clippy `-D warnings`, tests, cargo-deny) must be green before you call work done. Run it and read the output.
- **Commits and PRs must appear as the user's own**: plain `git commit` with the configured identity. No `Co-Authored-By` trailers, no "Generated with ..." lines, no AI attribution, never `--author`.
- No secrets in git; no hard-coded domains, ports or model names; new behaviour behind a feature flag; permissive licences only.
- Ask the user before outward-facing actions: push, publish, public exposure, real email.
