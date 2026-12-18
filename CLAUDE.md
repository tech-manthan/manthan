# Manthan

Self-hosted LLM platform + Claude Code-class coding agent, built in Rust.

- **Manthan Server**: OpenAI-compatible LLM gateway (accounts, invites, API keys, quotas, multi-model, feature flags) running open-weight models through llama.cpp now, vLLM/SGLang later.
- **Manthan Agent / CLI `manthan`**: headless agent engine + terminal UI; later VS Code extension, ACP adapter, and Manthan Editor (rscode fork).

## Current state (2026-12-19)
Planning is done; **no code exists yet. Start with Phase 0.**

## Read before working
1. `docs/phases/README.md`: phase order and the **multi-agent working rules** (contracts first, path ownership, worktrees, definition of done). Follow them.
2. The phase document you are working on: `docs/phases/PHASE-N-*.md`.
3. `ARCHITECTURE-PLAN.md`: the full design (sections are referenced from the phase docs).
4. Once they exist: `docs/specs/` (binding contracts) and `docs/adr/` (decisions).

## Fixed decisions
- Name: Manthan. Rust stable for server/agent/CLI. One Cargo workspace in this directory.
- Test machine: MacBook Air M4, 16 GB. Run inference natively (llama-server sidecar, Metal), never in Docker on the Mac. Small models only (~4–8B Q4).
- Domain: free Tailscale Funnel `*.ts.net` for now; **every URL comes from config** (`public_url`). Never hard-code domains, ports, or model names.
- Sign-up: open sign-up **and** invites, each switchable by flag. Default while testing: `invite_only`.
- **Every setting is a typed, layered, runtime feature flag** (ARCHITECTURE-PLAN §12.3). New behaviour goes behind a flag.
- Permissive-licence dependencies only (MIT/Apache-2.0/BSD/ISC/Zlib/MPL-2.0).
- License of Manthan itself: undecided (personal use for now).

## Commands (available after Phase 0.A)
- `just check`: fmt, clippy `-D warnings`, tests, cargo-deny. Must be green before merging.
- `just test`, `just run`, `just migrate`, `just web`
- `python3 scripts/render_diagrams.py <file.md>...`: render Mermaid blocks to PNG and embed them.

## Rules
- Verify before claiming done: run the command and read its output. Report failures plainly.
- Diagrams: the user's Markdown viewer does not render Mermaid. Always render with `scripts/render_diagrams.py` so a PNG sits above the source.
- Ask the user before outward-facing actions: pushing to a git remote, creating repos, publishing packages or extensions, enabling public exposure (Tailscale Funnel/Cloudflare), sending email to real addresses.
- No secrets in git. `.env*`, `models/`, `data/` are ignored.
- Each phase ends with a report in `docs/phases/reports/` and the user's approval before the next phase starts.
