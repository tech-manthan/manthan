# Manthan

Self-hosted LLM platform + Claude Code-class coding agent, built in Rust.

- **Manthan Server**: OpenAI-compatible LLM gateway (accounts, invites, API keys, quotas, multi-model, feature flags) running open-weight models through llama.cpp now, vLLM/SGLang later.
- **Manthan Agent / CLI `manthan`**: headless agent engine + terminal UI; later VS Code extension, ACP adapter, and Manthan Editor (rscode fork).

## Current state (2026-12-29)
- **Phase 0** (foundation) approved 2026-12-19. **Phase 1** (Manthan Server MVP) approved 2026-12-24; the server runs live on this Mac from `main`, behind Tailscale Funnel.
- **Phase 2** (agent + CLI MVP) approved 2026-12-25 (report `docs/phases/reports/PHASE-2-report.md`). Also merged: React web UI (ADR-0019), docs site at `/docs`, production email, product website (`web/site`), server front page.
- **Phase 3** (Server v1) built 2026-12-25 to 2026-12-28; report `docs/phases/reports/PHASE-3-report.md` (51 of 54 items done; SAML, image publishing and the legal review wait for the user). The live server runs on PostgreSQL 16.
- **Phase 4** (Agent v1) started 2026-12-28. On that day the user asked for continuous development, phase after phase, without waiting for approval between phases; outward-facing steps still need the user. Checklist and waves: `docs/phases/PHASE-4-status.md`.
- Deferred by the user to the end of the whole work: Turnstile, publishing Docker images, monitoring set-up on the Mac, the SAML decision, publishing the client libraries.

## Read before working
1. `docs/phases/README.md`: phase order and the **multi-agent working rules** (contracts first, path ownership, worktrees, definition of done). Follow them.
2. `CONTRIBUTING.md`: branches, commits, worktree workflow, change requests.
3. The phase document you are working on: `docs/phases/PHASE-N-*.md`.
4. `ARCHITECTURE-PLAN.md`: the full design (sections are referenced from the phase docs).
5. `docs/specs/` (binding contracts) and `docs/adr/` (decisions), as they fill in during Phase 0.

## Fixed decisions
- Name: Manthan. Rust stable for server/agent/CLI. One Cargo workspace in this directory.
- Test machine: MacBook Air M4, 16 GB. Run inference natively (llama-server sidecar, Metal), never in Docker on the Mac. Small models only (~4–8B Q4).
- Domain: free Tailscale Funnel `*.ts.net` for now; **every URL comes from config** (`public_url`). Never hard-code domains, ports, or model names.
- Sign-up: open sign-up **and** invites, each switchable by flag. Default while testing: `invite_only`.
- **Every setting is a typed, layered, runtime feature flag** (ARCHITECTURE-PLAN §12.3). New behaviour goes behind a flag.
- Permissive-licence dependencies only (MIT/Apache-2.0/BSD/ISC/Zlib/MPL-2.0).
- License of Manthan itself: Functional Source License FSL-1.1-ALv2 (`LICENSE.md`, licensor Manthan Sharma; each version becomes Apache-2.0 two years after release), decided 2026-12-25. Cargo and npm manifests say `FSL-1.1-ALv2`. Pricing plan: free for personal use, paid team and enterprise plans later.
- Workspace lints: `unsafe_code = forbid`, `missing_docs = warn`, clippy pedantic = warn (errors under `-D warnings`).

## Commands (`just --list` shows all)
- `just check`: `fmt-check` + `clippy` + `test` + `deny`. Must be green before merging.
- `just fmt` / `just fmt-check`: format / check formatting (`cargo fmt --all`).
- `just clippy`: `cargo clippy --workspace --all-targets -- -D warnings`.
- `just test`: `cargo test --workspace`.
- `just deny`: `cargo deny check` (licences, advisories, bans).
- `just run *ARGS`: run `manthan-server` with args passed through (`serve` arrives in Phase 1).
- `just migrate`: apply sqlx migrations from `crates/manthan-db/migrations` (needs `sqlx-cli`, `DATABASE_URL`).
- `just diagrams <file.md>...` (= `python3 scripts/render_diagrams.py <file.md>...`): render Mermaid blocks to PNG and embed them.
- `just web`: build the admin UI in `web/admin` (Phase 1).
- `scripts/setup-mac.sh` (from 0.E): idempotent Homebrew setup of llama.cpp, just, sqlx-cli, oha, node; prints versions.

## Worktrees
One worktree + branch per workstream: `.worktrees/<branch-slug>` (git-ignored) on branch `ws/p<N>-<letter>-<slug>`, e.g. `git worktree add .worktrees/p1-c-auth -b ws/p1-c-auth main`. Edit only the paths your workstream owns; anything else goes through `docs/phases/requests.md`. Only the coordinator merges to `main`.

## Rules
- Verify before claiming done: run the command and read its output. Report failures plainly.
- No internal plan labels (phase/workstream/request numbers like 2.F or request 106) in code or code comments; say what is meant in plain words. Labels belong in `docs/phases` and `docs/specs`.
- **Commits and PRs must appear as the user's own**: plain `git commit` with the configured git identity. No `Co-Authored-By` trailers, no "Generated with ..." lines, no AI attribution, never `--author`. Conventional Commits (see `CONTRIBUTING.md`).
- Diagrams: the user's Markdown viewer does not render Mermaid. Always render with `scripts/render_diagrams.py` so a PNG sits above the source.
- Ask the user before outward-facing actions: pushing to a git remote, creating repos, publishing packages or extensions, enabling public exposure (Tailscale Funnel/Cloudflare), sending email to real addresses.
- Never edit an applied migration file, not even a comment: the server will refuse to start. Add a new migration and its line in `crates/migrations.sha256`.
- No secrets in git. `.env*`, `models/`, `data/`, `*.gguf` are ignored.
- Each phase ends with a report in `docs/phases/reports/` and the user's approval before the next phase starts.
