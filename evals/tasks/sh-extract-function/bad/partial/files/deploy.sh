#!/usr/bin/env bash
# Copies build output to a target directory and logs each step.
set -euo pipefail
src="${1:?usage: deploy.sh SRC DEST}"
dest="${2:?usage: deploy.sh SRC DEST}"

log() {
  echo "[$(basename "$0")] $*" >&2
}

log "checking $src"
[ -d "$src" ] || { echo "no such directory: $src" >&2; exit 1; }

log "creating $dest"
mkdir -p "$dest"

echo "[$(basename "$0")] copying files" >&2
cp -R "$src"/. "$dest"/

log "done: $(find "$dest" -type f | wc -l | tr -d ' ') files"
