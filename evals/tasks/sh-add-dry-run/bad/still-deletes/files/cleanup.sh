#!/usr/bin/env bash
set -eu
[ "${1:-}" = "-n" ] && shift
dir="${1:?usage: cleanup.sh [-n] DIR}"
for file in "$dir"/*.tmp; do
  [ -e "$file" ] || continue
  rm -- "$file"
  echo "would remove $file"
done
