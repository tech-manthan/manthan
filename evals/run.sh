#!/usr/bin/env bash
# Runs the eval runner (`manthan-eval`) from the repository root; the stand-in for `just eval`
# until that recipe exists (docs/phases/requests.md). Arguments that start with an option go to
# `manthan-eval run`, so these are the same:
#   evals/run.sh --model <id> --base-url <url> [--api-key-env VAR]
#   evals/run.sh run --model <id> --base-url <url> [--api-key-env VAR]
# Other subcommands: `evals/run.sh check-tasks`, `evals/run.sh list`. See evals/README.md.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
case "${1:-}" in
  "" | -*) set -- run "$@" ;;
esac
if [ "$1" = run ] && [ $# -eq 1 ]; then
  set -- run --help
fi
exec cargo run --quiet --manifest-path evals/runner/Cargo.toml --bin manthan-eval -- "$@"
