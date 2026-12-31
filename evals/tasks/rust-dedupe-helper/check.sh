source "$EVAL_LIB"
unchanged tests
[ -f src/util.rs ] || fail "src/util.rs does not exist"
n="$(grep -rEc 'fn clamp\b' src | awk -F: '{s+=$2} END {print s}')"
[ "$n" = 1 ] || fail "clamp is defined $n times in src/; expected once"
grep -Eq 'fn clamp\b' src/util.rs || fail "clamp is not in src/util.rs"
for f in geo audio ui; do grep -q 'clamp' "src/$f.rs" || fail "src/$f.rs no longer uses clamp"; done
cargo_test
