#!/usr/bin/env bash
# Prints the total number of lines of the files given as arguments.
total=0
for file in "$@"; do
  n=$(wc -l < "$file")
  total=$((total + n))
done
echo "$total"
