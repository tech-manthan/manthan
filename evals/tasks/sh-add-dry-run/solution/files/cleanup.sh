#!/usr/bin/env bash
# Deletes the *.tmp files directly inside DIR; with -n, only says what it would delete.
set -eu
dry_run=false
if [ "${1:-}" = "-n" ]; then
  dry_run=true
  shift
fi
dir="${1:?usage: cleanup.sh [-n] DIR}"
for file in "$dir"/*.tmp; do
  [ -e "$file" ] || continue
  if $dry_run; then
    echo "would remove $file"
  else
    rm -- "$file"
    echo "removed $file"
  fi
done
