#!/usr/bin/env bash
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
printf 'a\nb\n' > "$dir/one"
printf 'c\nd\ne\n' > "$dir/two"
got=$(bash ./count_lines.sh "$dir/one" "$dir/two")
if [ "$got" = 5 ]; then
  echo ok
else
  echo "expected 5, got '$got'"
  exit 1
fi
