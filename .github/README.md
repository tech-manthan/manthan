# CI and quality gates

## GitHub Actions (`workflows/ci.yml`)

Runs on pushes to `main`, on pull requests, and by hand (`workflow_dispatch`). A newer push to the
same branch cancels the older run.

| Job | Runs on | Steps |
|---|---|---|
| `check` | macOS arm64, Linux x86_64, Windows x86_64 | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, `cargo build --workspace --release --locked` |
| `cargo-deny` | Linux | `cargo deny check --all-features` (licences, advisories, bans, sources; policy in `/deny.toml`) |
| `actionlint` | Linux | lints the workflow files |

- The Rust toolchain comes from `/rust-toolchain.toml` (a pinned version + rustfmt + clippy).
- `Swatinem/rust-cache` caches the cargo registry and `target/`; only `main` saves the cache.
- Jobs get read-only repository access (`permissions: contents: read`); checkout does not keep the token.
- Actions are pinned to commit SHAs with the release tag in a comment. To update one, look up the
  new tag's commit SHA (`gh api repos/OWNER/REPO/commits/TAG --jq .sha`) and replace both.

The same gates run locally with `just check`. Run `actionlint` before changing a workflow.

## cargo-deny (`/deny.toml`)

- Licences: ADR-0015 permissive list (MIT, Apache-2.0, BSD-2/3-Clause, ISC, Zlib, MPL-2.0) plus
  `Apache-2.0 WITH LLVM-exception` and `Unicode-3.0`; reasons are in the file. Our own crates are
  unpublished and skipped.
- Advisories: every RustSec advisory and yanked crate fails the check; exceptions go in `ignore`
  with a reason.
- Bans: duplicate semver-incompatible versions fail (dev-only duplicates allowed); exceptions go in
  `skip` with a reason. `openssl-sys` is banned (we use rustls).
- Sources: crates.io only.

## Pre-commit hook (`/lefthook.yml`)

`rustfmt --check` on staged `.rs` files and `cargo clippy -D warnings` on the crates they belong to
(whole workspace if `Cargo.toml` or `Cargo.lock` changed).

```sh
brew install lefthook
lefthook install            # once per clone; writes .git/hooks/pre-commit
lefthook run pre-commit     # run by hand
```

Git worktrees share the main checkout's `.git/hooks`, so installing once covers every worktree.
Note that `lefthook run` also installs the hook if it is missing; pass `--no-auto-install` to avoid that.

## Pull requests

`pull_request_template.md` carries the definition-of-done checklist from `docs/phases/README.md`.
