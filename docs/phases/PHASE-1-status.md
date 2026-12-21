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
- Contract additions over `interfaces.md` (listed there under "Additions made in 1.0"):
  - flags: `FlagAdmin` trait, `FlagDef`, `FlagsExt` accessors, `ModelFlagDefaults`.
  - db: `HealthRepo`, `DeviceCodeRepo::count_pending_for_ip`, `PlanRepo::count_users`, `UserRepo::counts`, `UsageRepo::totals_since`.
  - auth: `Accounts` trait (below). backends: `ModelManager::{reload, shutdown}`.
  - router: `Router::{limits, queue_stats, reload_models}`; `QueueTicket::new`, `Lease::new`, `LeaseGuard` so fakes can build them.

## Decisions by the user during the phase (2026-12-19)
- `0BSD` is allowed (ADR-0015), so `SmtpMailer` uses `lettre`. Sending to real addresses still needs the user's go-ahead.
- The Mac is for testing only. The server will be deployed on another laptop later, so do not expose the Mac publicly; keep ops material host-independent.

## Red-team branch (`fix/p0-redteam`)
Set 1 (`0100f18`: protocol, migration, specs) is merged with 1.0. Set 2 (`a3b7e68`: tooling, `[bans.build]`, report statuses) is merged; no third set is planned. Its effects: `just check` also runs `scripts/test-tooling.sh`; the pre-commit hook needs `gitleaks`; toolchain pinned to 1.100.1; new crates with build scripts must be listed in `deny.toml`; fixtures named `*.db`, `*.sqlite*`, `credentials*.json` need `git add -f`.
All R4 findings, R5-1 to R5-4, R2-4, R2-9, R2-11 and the R1-1 parse semaphore are contracts only: closed when their named tests in `threat-model.md` pass (checked in 1.V).

## Open contract questions
- `UserRepo::anonymise`: the spec does not cover `waitlist.email*` and `invites.email_lock`, so an address could survive erasure. 1.B proposes the fix in a request row. The user's audit rows keep the entry but lose `ip` and `user_agent`.
- 1.D replaces the placeholder `validate_extra_args` / `validate_env_passthrough`, which refuse every non-empty list.

## Plan (at most 4 agents at once)
1. 1.0 contract → `main`.
2. 1.A config+flags, 1.B db, 1.C auth, 1.D backends.
3. As slots free: 1.E router, 1.G telemetry, 1.F gateway.
4. 1.H admin UI, 1.I ops/doctor, 1.J tests and load test.
5. Reviewer on each merge; verifier for 1.V; stop at `reports/PHASE-1-report.md` for approval.

## Progress
| Step | State |
|---|---|
| 1.0 | done: contract code in all crates, fakes, red-team set 1 |
| Red-team set 2 | done: merged as `a3b7e68` |
| 1.A | done: merged as `4db17cd` |
| 1.B | done: merged as `6a36959`; also run against Postgres 16 (152 passed) |
| 1.D | done: merged as `8092072`; also run against a real llama-server with the tiny model (6 passed) |
| 1.E | done: merged as `5882d74`; the review fixed a stale quota read (test `an_old_counter_value_is_noticed_...`) |
| Review of 1.A, 1.B | done: fixes merged (2026-12-21); contracts changed, see interfaces.md |
| 1.G | done: merged as `1b0dd35` |
| 1.C | built on `ws/p1-c-auth` (120+ tests); review point 1 (limiter flush) fixed in `d4b1704`. Left before merge: rebase on main and switch to the new repository calls (rehash compare-and-set, `sessions.create(.., verified_phc)`, `ApiKeyGuard`, `last_admin`, device consume); review points 2 (device approval checked in the DB at consume, new migration), 3 (remember the replay before fallible steps after `rotate`), 4 (ADR-0008 m/t table), 5 (separate outbox budgets), 6 (api.md: disabled user's refresh is 401 `invalid_refresh_token`); replay tests after 10 s and same /64 |
| 1.F | next, when a slot is free |

## Coordinator to do
- After `fix/p1-ab-review` is merged: rows 50 (`role` in `Admission`), 51 (`retry_after` in `BackendError::Unavailable`) 52 and 62 (spec texts) and 63 (restart and load-time metrics), before 1.F starts. Rows 53 and 61 go to 1.F. Row 60 (TLS for OTLP over gRPC) stays open; not needed while OTLP is off.
- Request row 35 (a) and (b) go to 1.F; rows 33 to 37 are otherwise done.
- Windows CI: `manthan-backends` uses `std::os::unix` without a fallback, so the Windows job will fail when CI first runs. Decide when the deployment laptop's OS is known.
