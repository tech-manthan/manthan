#!/usr/bin/env bash
# Copies build output to a target directory and logs each step.
set -euo pipefail
src="${1:?usage: deploy.sh SRC DEST}"
dest="${2:?usage: deploy.sh SRC DEST}"

echo "[$(basename "$0")] checking $src" >&2
[ -d "$src" ] || { echo "no such directory: $src" >&2; exit 1; }

echo "[$(basename "$0")] creating $dest" >&2
mkdir -p "$dest"

echo "[$(basename "$0")] copying files" >&2
cp -R "$src"/. "$dest"/

echo "[$(basename "$0")] done: $(find "$dest" -type f | wc -l | tr -d ' ') files" >&2
