#!/usr/bin/env bash
# Deletes the *.tmp files directly inside DIR.
set -eu
dir="${1:?usage: cleanup.sh DIR}"
for file in "$dir"/*.tmp; do
  [ -e "$file" ] || continue
  rm -- "$file"
  echo "removed $file"
done
