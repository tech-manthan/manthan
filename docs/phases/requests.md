# Cross-workstream change requests

A workstream that needs a change in a path it does not own, or in a contract (`docs/specs/`, shared traits, protocol types), adds an entry here and tells the coordinator. The coordinator makes or approves the change and records the outcome.

## How to file
1. Add a row at the bottom of the table with the next number, today's date, your workstream (e.g. `1.C (auth)`), the exact path or contract, and what you need and why.
2. Set **Status** to `Open` and commit it on your own branch (`docs: request <short what>`). Tell the coordinator.
3. Keep working against mocks/fakes; don't edit the path yourself unless the row says it is approved for you.
4. The coordinator updates Status and fills in **Resolution / commit**.

**Status values**: `Open` (filed, waiting) · `Pre-approved` (coordinator approved it up front, as part of the phase plan) · `Approved` (coordinator agreed; the resolution says who makes the change) · `Done` (change merged; commit hash recorded) · `Rejected` (with the reason). Contract changes also need an ADR update and the user's approval before `Approved`.

| # | Date | From (workstream) | Path / contract | What and why | Status | Resolution / commit |
|---|---|---|---|---|---|---|
| 1 | 2026-12-19 | 0.C (specs) | `Cargo.toml` `[workspace.dependencies]`, `crates/manthan-protocol/Cargo.toml`, `Cargo.lock` | Protocol types need serde, serde_json, uuid (v7, serde), thiserror; dev: pretty_assertions. Removed from 0.A to keep the stub warning-free | Pre-approved by coordinator | 0.C adds them in its branch; only 0.C changes deps in Phase 0 |
