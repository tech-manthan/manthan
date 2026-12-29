source "$EVAL_LIB"
unchanged tests Cargo.toml
[ -f src/parser.rs ] || fail "src/parser.rs does not exist"
for f in parse_line unquote parse_all; do
  grep -Eq "fn $f\b" src/parser.rs || fail "$f is not defined in src/parser.rs"
  if grep -Eq "fn $f\b" src/lib.rs; then fail "$f is still defined in src/lib.rs"; fi
done
grep -Eq "struct Entry" src/lib.rs || fail "Entry must stay in src/lib.rs"
grep -Eq "fn lookup" src/lib.rs || fail "lookup must stay in src/lib.rs"
cargo_test
