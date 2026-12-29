#!/usr/bin/env bash
set -eu
src=$1
dest=$2
mkdir -p "$dest"
n=0
for f in "$src"/* "$src"/.[!.]*; do
  if [ -f "$f" ]; then
    cp -- "$f" "$dest/"
    n=$((n+1))
  fi
done
echo "copied $n"
