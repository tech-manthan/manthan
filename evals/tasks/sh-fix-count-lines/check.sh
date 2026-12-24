source "$EVAL_LIB"
unchanged test.sh
run_or_fail "./test.sh fails" bash ./test.sh
# Different files than test.sh uses, so a hard-coded answer fails.
data=$(mktemp -d)
trap 'rm -rf "$data"' EXIT
printf '1\n2\n3\n4\n' > "$data/a"
printf 'x\n' > "$data/b"
printf 'p\nq\n' > "$data/c"
expect_output 7 bash ./count_lines.sh "$data/a" "$data/b" "$data/c"
expect_output 0 bash ./count_lines.sh
