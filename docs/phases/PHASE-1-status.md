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
| 1.C | done: merged 2026-12-21 after review (all 6 points fixed; 134 auth tests; db pg-tests 212 passed) |
| 1.F | done: merged 2026-12-23 after review (M1–M4, L1–L11 fixed; requests 70, 75, 76, 77 done; 650 workspace tests). Open: 72 (OpenAPI schemas), 73 (ui.dev_proxy), 74, 78, 82, 83 (atomic audit) |
| 1.H | done: merged 2026-12-23 after review (M1, M2, L1–L6 fixed; plans, model creation, aliases, usage and user create/delete pages added; 62 UI tests). Not yet run against the real gateway |
| 1.G fix | the live log-level reload asked the wrong subscriber when rebuilding tracing's callsite cache; fixed and merged 2026-12-23 (`fix/telemetry-reload`) |
| 1.I | merged 2026-12-23 after review (H1, H2, M1–M5, L1–L10 fixed). Dry-run by default; PowerShell and systemd checks not yet run (need CI, request 79). Left: `doctor` after 1.F; requests 77–81 |
| 1.I doctor | **done**, merged 81aff4b: read-only `doctor` (config, files, database, llama-server, models, checksums, memory, disk, listener, exposure, public URL + TLS, SSE); live run 16 ok, 2 warn, 0 fail, SSE skipped (no key). Open: request 87 (env prefix for the doctor key) |
| 1.J | **done**, merged 4ec99ca: 31 end-to-end tests, OpenAI SDK suites (Python 9/9, Node 7/7), threat-model coverage check, load test (`PHASE-1-loadtest.md`: ~20–25 tok/s total on qwen3-4b, TTFT p50 0.2 s at 1 stream, 429 on queue overflow, nothing billed after a disconnect). Open: request 90 (doctor tests named in the threat model) |
| 1.H2 | **done**, merged c1c7812: sidebar shell, split public pages, live model panel, light and dark tokens; login hang fixed (headless Chrome never grants Web Locks, so refresh falls back after 3 s). Tooling test made independent of a live `manthan.toml`. Live server rebuilt and restarted 2026-12-23 |
| 1.K | **done**, merged f29546a: Hugging Face search/files/install with resume and SHA-256 + GGUF checks, Ollama import (copy by default), `manthan-server models` CLI, `/admin/catalog` page, migration 0003. Review H1, M1–M4 and L1–L10 fixed. Open: request 85 (load-time check of shards 2..N). Live: `models.catalog.enabled = true` since 2026-12-23; Ollama import off (no Ollama on this Mac) |
| 1.L | **done**, merged 152bb71: request rows 41, 43–45, 52, 60, 62, 71–74, 80–83, 85, 87, 90 closed (atomic admin writes + audit, every shard checked at load, OpenAPI schemas, member invite cap flag, OTLP gRPC TLS, doctor threat tests). 775 tests; pg-tests 232 passed. Next: portability (78, 79) |

## Notes for the next coordinator session
- Agents' "CONTEXT WARNING" hook measures the parent session, not the agent; tell each agent to ignore it.
- The user's open decisions: a larger breached-password list (request 46), and the deployment laptop's OS (Windows needs work in manthan-backends).
- A PostgreSQL 18 system service runs on port 5432 (/Library/PostgreSQL/18). Not ours; use throwaway Homebrew Postgres 16 clusters on other ports.
- Merge scripts must stop on conflict; `requests.md` rows conflict at every merge (keep both sides, drop duplicate rows).

## Coordinator to do
- After `fix/p1-ab-review` is merged: rows 50 (`role` in `Admission`), 51 (`retry_after` in `BackendError::Unavailable`) 52 and 62 (spec texts) and 63 (restart and load-time metrics), before 1.F starts. Rows 53 and 61 go to 1.F. Row 60 (TLS for OTLP over gRPC) stays open; not needed while OTLP is off.
- Request row 35 (a) and (b) go to 1.F; rows 33 to 37 are otherwise done.
- Portability (user decision 2026-12-23: deploy on any OS). After 1.F merges, run a workstream that puts the `std::os::unix` uses (manthan-backends process/files/log, manthan-auth mail/jwt, manthan-db pool) behind per-OS modules: Job Objects for the sidecar and owner-only ACLs on Windows. Add CI on macOS, Linux and Windows. 1.I covers launchd, systemd and Windows service files plus the per-OS docs.
- Request 46 (larger breached-password list): done, merged 2026-12-23 (0f37ea5). 96,516 entries from SecLists' xato-net 100k file (SecLists MIT; data released to the public domain by Mark Burnett in 2015, a claim checked only through a press quote; see crates/manthan-auth/src/passwords/NOTICE.md). Adds about 742 KiB to the binary and about 1 µs per lookup.
