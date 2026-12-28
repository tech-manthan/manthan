# Contributing to Manthan

How work is organised in this repo, for people and agents alike. The phase plan and the reasons behind these rules are in [`docs/phases/README.md`](docs/phases/README.md); project instructions are in [`CLAUDE.md`](CLAUDE.md).

## 1. Branches

| Kind | Pattern | Example |
|---|---|---|
| Phase workstream | `ws/p<N>-<letter>-<slug>` | `ws/p1-c-auth`, `ws/p0-g-workflow` |
| Bug fix outside a workstream | `fix/<slug>` | `fix/sse-keepalive-interval` |
| Docs-only change outside a workstream | `docs/<slug>` | `docs/adr-index-typo` |

`main` is always green (`just check` passes). Nobody commits to `main` directly except the coordinator when merging.

## 2. Commits

[Conventional Commits](https://www.conventionalcommits.org/): `<type>(<scope>): <summary>`, summary in the imperative, lower case, no trailing full stop, under ~72 characters.

- **Types**: `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `build`, `ci`, `chore`.
- **Scopes**: the crate name without the `manthan-` prefix: `config`, `flags`, `protocol`, `db`, `telemetry`, `auth`, `backends`, `router`, `gateway`, `server`; or an area: `web`, `scripts`, `deploy`, `specs`, `adr`, `ci`. Omit the scope for repo-wide changes.
- Breaking change to a contract: `feat(protocol)!: ...` plus a `BREAKING CHANGE:` footer.

Examples:

```
feat(auth): hash passwords with argon2id
fix(gateway): send SSE keep-alive comment every 15 s while queued
docs(specs): add error code table
test(protocol): round-trip OpenAI chat completion fixtures
build: add serde and uuid to workspace dependencies
ci: cache cargo registry with rust-cache
```

Keep commits small and reviewable: one logical change each.

### Authorship
**Commits and PRs must appear as the user's own.** Use plain `git commit` with the git identity already configured in the repo. No `Co-Authored-By` trailers, no "Generated with ..." lines, no AI attribution in messages or PR bodies, and never `--author`.

## 3. Worktree workflow

Each workstream gets its own git worktree under `.worktrees/` (git-ignored), named after the branch without the `ws/` prefix.

```bash
# Coordinator, from the main checkout: create the worktree and branch from main
git worktree add .worktrees/p1-c-auth -b ws/p1-c-auth main

# Workstream agent: work only inside it
cd .worktrees/p1-c-auth

# At least daily: rebase on the latest main
git fetch --all --prune   # only if a remote exists
git rebase main

# Before asking for a merge
just check

# Coordinator, after merging: remove the worktree and branch
git worktree remove .worktrees/p1-c-auth
git branch -d ws/p1-c-auth
```

- Never edit the main checkout or another workstream's worktree.
- **Only the coordinator merges to `main`**, and only when the branch is rebased on `main` and `just check` is green.
- `git worktree list` shows what is active.

## 4. Path ownership and change requests

- Each workstream in a phase doc lists the paths it owns. Edit only those.
- Shared files (`Cargo.toml` workspace members and `[workspace.dependencies]`, `Cargo.lock`, CI config) are edited only by the coordinator, unless a request pre-approves it.
- Contracts in `docs/specs/`, shared traits and protocol types are binding; changing one needs an ADR update and the user's approval.
- Need a change outside your paths, or in a contract? Add a row to [`docs/phases/requests.md`](docs/phases/requests.md) (who, what, why), tell the coordinator, and keep working against mocks/fakes meanwhile. The coordinator makes or approves the change and records the outcome in that row.

## 5. Definition of done (every task)

From [`docs/phases/README.md`](docs/phases/README.md) §5:

- Tests first where practical (unit tests in the crate, integration tests in `tests/`).
- `just check` passes: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo deny check`, `scripts/test-tooling.sh`.
- Public items documented; module header says what the module is for.
- **Code style**: no internal plan labels (phase/workstream/request numbers like 2.F or request 106) in code or code comments; say what is meant in plain words. Labels belong in `docs/phases` and `docs/specs`.
- Spec/doc updated if behaviour changed. New behaviour is **behind a feature flag** (see ARCHITECTURE-PLAN §12.3).
- The phase doc's checklist item is ticked with the commit hash.
- **Verify before claiming done**: run the command, read the output. Report failures as failures.

## 6. Commands

Run `just --list` for the full set. The ones you need most:

| Command | Does |
|---|---|
| `just check` | `fmt-check`, `clippy`, `test`, `deny`, `tooling`: the merge gate |
| `just fmt` | Format the workspace |
| `just test` | `cargo test --workspace` |
| `just run <args>` | Run `manthan-server` |
| `just migrate` | Apply sqlx migrations (`crates/manthan-db/migrations`) |
| `just diagrams <file.md>...` | Render Mermaid to PNG (wraps `python3 scripts/render_diagrams.py`) |
| `just web` | Build the admin UI (Phase 1) |
| `scripts/setup-mac.sh` | Set up the Mac dev/inference environment (from Phase 0.E) |

Some agent checks need extra tools (pdfium, ffmpeg, whisper.cpp, the GitHub MCP server, Linux or
Windows for the sandbox). [`docs/ops/agent-test-setup.md`](docs/ops/agent-test-setup.md) says how
to install them and which token to use.

## 7. Hard rules

- **Diagrams**: write Mermaid, then run `python3 scripts/render_diagrams.py <file.md>` so a rendered PNG sits above the source. The user's Markdown viewer does not render Mermaid.
- **No secrets in git.** Use `.env` (ignored). `.env*`, `models/`, `data/`, `*.gguf`, `*.pem`, `*.key` are ignored; keep it that way. No hard-coded domains, ports or model names: config or flags only.
- **Permissive licences only** for dependencies: MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0. `cargo deny` enforces it.
- No `unsafe` (workspace lint `unsafe_code = forbid`) outside crates that document it in their README (OS glue only).
- **Ask the user before anything outward-facing**: pushing to a remote, creating repos, publishing packages or extensions, enabling public exposure (Tailscale Funnel / Cloudflare), sending email to real addresses.
