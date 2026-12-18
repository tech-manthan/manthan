# Cross-workstream change requests

A workstream that needs a change in a path it does not own, or in a contract (`docs/specs/`, shared traits, protocol types), adds an entry here and tells the coordinator. The coordinator makes or approves the change and records the outcome.

| # | Date | From (workstream) | Path / contract | What and why | Status | Resolution / commit |
|---|---|---|---|---|---|---|
| 1 | 2026-12-19 | 0.C (specs) | `Cargo.toml` `[workspace.dependencies]`, `crates/manthan-protocol/Cargo.toml`, `Cargo.lock` | Protocol types need serde, serde_json, uuid (v7, serde), thiserror; dev: pretty_assertions. Removed from 0.A to keep the stub warning-free | Pre-approved by coordinator | 0.C adds them in its branch; only 0.C changes deps in Phase 0 |
