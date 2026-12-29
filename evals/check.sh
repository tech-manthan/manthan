#!/usr/bin/env bash
# Checks the eval suite without a model: formatting and clippy for the runner, its tests
# (every checker against its reference solutions, and full runs against a scripted local
# endpoint), shell and Python syntax of every task, and `check-tasks` over the whole suite.
# `just check` covers the runner as part of the workspace; this is the quick check for
# someone working on tasks. Media cases need MANTHAN_TEST_PDFIUM_LIBRARY and
# MANTHAN_TEST_WHISPER_MODEL (skipped when unset, unless MANTHAN_TEST_MEDIA_REQUIRE=1).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
cargo fmt -p manthan-evals -- --check
cargo clippy -p manthan-evals --all-targets -- -D warnings
cargo test -p manthan-evals
shopt -s nullglob
bash -n evals/run.sh evals/check.sh evals/tasks/lib.sh evals/tasks/*/check.sh
# Python the checkers and fake servers run (not the sample repos, which may be broken on purpose).
find evals/tasks/_fixtures evals/tasks/*/verify.py evals/tasks/*/home -name '*.py' -print0 2>/dev/null |
  xargs -0 python3 -I -c '
import ast, sys
for path in sys.argv[1:]:
    ast.parse(open(path, encoding="utf-8").read(), path)
'
cargo run --quiet -p manthan-evals --bin manthan-eval -- check-tasks --tasks evals/tasks
