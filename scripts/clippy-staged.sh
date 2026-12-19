#!/usr/bin/env bash
# Pre-commit: clippy on the crates that the given staged files belong to, or on the whole workspace
# when a root manifest changed. Called by lefthook with the staged file names.
#
# File names are untrusted (a branch can contain any directory name): a crate name must be plain
# and exist, and reaches cargo only as --package=<name>, never as a flag of its own (R3-3).
set -euo pipefail

args=()
for f in "$@"; do
  case "$f" in
    crates/*/*)
      name="${f#crates/}"
      name="${name%%/*}"
      if [[ ! "$name" =~ ^[a-z0-9_][a-z0-9_-]*$ ]]; then
        printf 'error: refusing crate directory name %q\n' "$name" >&2
        exit 1
      fi
      # A deleted crate has no manifest any more; the root manifest change covers it.
      [[ -f "crates/$name/Cargo.toml" ]] || continue
      [[ " ${args[*]-} " == *" --package=$name "* ]] || args+=("--package=$name")
      ;;
    *)
      args=(--workspace)
      break
      ;;
  esac
done
[[ ${#args[@]} -gt 0 ]] || exit 0
echo "cargo clippy ${args[*]} --all-targets -- -D warnings"
cargo clippy "${args[@]}" --all-targets -- -D warnings
