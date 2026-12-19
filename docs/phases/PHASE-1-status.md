# Phase 1 coordination status

Working notes of the Phase 1 coordinator, so any session can resume. Updated at each merge.

## Rules for every Phase 1 agent
- Read `CLAUDE.md`, `CONTRIBUTING.md`, `docs/phases/README.md`, your section of `PHASE-1-server-mvp.md`, and the specs it touches. The specs are binding; the stub crates are the contract in code.
- Work only in your worktree `.worktrees/p1-<letter>-<slug>` on `ws/p1-<letter>-<slug>`, and only in the paths you own. Never touch another worktree or `main`. Anything else: add a row to `docs/phases/requests.md`, report it, and keep going with fakes.
- Dependencies are pre-approved in the root `Cargo.toml`; `Cargo.toml`/`Cargo.lock`/`deny.toml` are coordinator-owned. Need a new crate: request it.
- Commits: plain `git commit`, configured identity, Conventional Commits. No `Co-Authored-By`, no "Generated with", no AI attribution, no `--author`.
- Never push, add remotes, expose the server (Funnel/Cloudflare) or send real email. `llama-server` binds 127.0.0.1 only. Kill only processes you started.
- No hard-coded domains, ports or model names. New behaviour sits behind a flag. Permissive licences only.
- 16 GB Mac, about 35 GB free disk, other builds running: use `cargo -j 4`, test your own crate while iterating, full `just check` before reporting. Do not download models; they are in `~/manthan-apps/models`.
- Tests first. Report failures as failures, with output.

## Decisions taken in 1.0
- Workspace `rust-version` 1.94 (sqlx 0.9). `toml` 0.8, the major figment uses; `tower-http` 0.6, the one reqwest uses. Duplicate skips with reasons are in `deny.toml`.
- `notify` is CC0-1.0, not an allowed licence: the flag file watcher polls mtime + content hash.
- JWT: `ed25519-dalek` directly (EdDSA only), no `jsonwebtoken` (its RustCrypto feature pulls `rsa`).
- `CDLA-Permissive-2.0` allowed (ADR-0015 amended; approved in the Phase 0 report).
- `Secret<T>` serializes as `<redacted>`, so figment's `Serialized` provider cannot supply secret defaults; 1.A must layer those another way.
- Flag values and rule conditions are parsed JSON in `FlagRepo` (`&Value`, `RuleMatch`), not text.
- Contract additions over `interfaces.md` (the spec gets them once `fix/p0-redteam` is merged):
  - flags: `FlagAdmin` trait, `FlagDef`, `FlagsExt` accessors, `ModelFlagDefaults`.
  - db: `HealthRepo`, `DeviceCodeRepo::count_pending_for_ip`, `PlanRepo::count_users`, `UserRepo::counts`, `UsageRepo::totals_since`.
  - auth: `Accounts` trait (below). backends: `ModelManager::{reload, shutdown}`.
  - router: `Router::{limits, queue_stats, reload_models}`; `QueueTicket::new`, `Lease::new`, `LeaseGuard` so fakes can build them.

## Waiting on the user
- `lettre` (SMTP mailer) pulls `quoted_printable`, licensed `0BSD`, which is not on the ADR-0015 list. Until approved, `SmtpMailer` is not built; `LogMailer` works.

## Red-team branch (`fix/p0-redteam`)
Owned by the `manthan-p0-redteam-fix` session: protocol crate, migration, specs, ADRs, scripts, CI. It was asked to land migration/protocol/spec fixes first and say when they are ready. Findings are in `docs/phases/reports/PHASE-0-redteam.md` on that branch. Merge between waves, then mirror trait changes in the stub crates.

## Plan (at most 4 agents at once)
1. 1.0 contract → `main`.
2. 1.A config+flags, 1.B db, 1.C auth, 1.D backends.
3. As slots free: 1.E router, 1.G telemetry, 1.F gateway.
4. 1.H admin UI, 1.I ops/doctor, 1.J tests and load test.
5. Reviewer on each merge; verifier for 1.V; stop at `reports/PHASE-1-report.md` for approval.

## Progress
| Step | State |
|---|---|
| 1.0 | config, flags, db traits and rows written; db fakes and the other crates in progress |
