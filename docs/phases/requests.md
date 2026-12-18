# Cross-workstream change requests

A workstream that needs a change in a path it does not own, or in a contract (`docs/specs/`, shared traits, protocol types), adds an entry here and tells the coordinator. The coordinator makes or approves the change and records the outcome.

| # | Date | From (workstream) | Path / contract | What and why | Status | Resolution / commit |
|---|---|---|---|---|---|---|
| 1 | 2026-12-19 | 0.C (specs) | `Cargo.toml` `[workspace.dependencies]`, `crates/manthan-protocol/Cargo.toml`, `Cargo.lock` | Protocol types need serde, serde_json, uuid (v7, serde), thiserror; dev: pretty_assertions. Removed from 0.A to keep the stub warning-free | Pre-approved by coordinator | 0.C adds them in its branch; only 0.C changes deps in Phase 0 |
| 2 (E-1) | 2026-12-19 | 0.E (Mac models) | `justfile` | Add recipes `setup-mac: scripts/setup-mac.sh`, `models *names: scripts/download-models.sh {{names}}`, `bench model: scripts/bench_llama_server.py --model {{model}} --extra "-lv 4"` so the new scripts are discoverable next to `just check` | Open | |
| 3 (E-2) | 2026-12-19 | 0.E (Mac models) | `docs/specs/` sidecar / threat-model specs (0.C, 0.D) | Findings from `docs/specs/test-models.md` §5 that the sidecar contract and threat model should reflect: `/health` is refused → 503 (loading) → 200; always pass `--host 127.0.0.1`, explicit `--ctx-size`/`--parallel`, `--alias <id>`, and a random per-launch `--api-key` (without it llama-server allows any origin via CORS; with it every endpoint except `/health` returns 401); `--fit` defaults to on; `--jinja` is on by default; tool-call `arguments` can be invalid JSON (tiny model) | Open | |
