#!/usr/bin/env bash
set -eu
src=$1
dest=$2
mkdir -p "$dest"
n=0
for f in $(ls "$src"); do
  if [ -f "$src/$f" ]; then
    cp "$src/$f" "$dest/"
    n=$((n+1))
  fi
done
echo "copied $n"
