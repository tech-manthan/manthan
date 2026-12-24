#!/usr/bin/env bash
# `just check` for the eval runner while it is a workspace of its own (docs/phases/requests.md):
# formatting, clippy with warnings as errors, the tests (including every checker against its
# reference solutions, and a full run against a scripted local endpoint), and cargo-deny.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
manifest=evals/runner/Cargo.toml
cargo fmt --manifest-path "$manifest" -- --check
cargo clippy --manifest-path "$manifest" --all-targets -- -D warnings
cargo test --manifest-path "$manifest"
# The root deny.toml (cwd); "unmatched skip" warnings are expected: this crate uses a subset.
cargo deny --manifest-path "$manifest" check
bash -n evals/run.sh evals/tasks/lib.sh evals/tasks/*/check.sh
