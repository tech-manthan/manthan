source "$EVAL_LIB"
unchanged src
[ -f tests/clamp.rs ] || fail "tests/clamp.rs does not exist"
[ "$(count '#\[test\]' tests/clamp.rs)" -ge 1 ] || fail "tests/clamp.rs has no #[test]"
cargo_test
# The tests must catch broken implementations: each mutant must make them fail.
for mutant in "$EVAL_TASK_DIR"/mutants/*.rs; do
  cp "$mutant" src/lib.rs
  if cargo test --offline --quiet >/dev/null 2>&1; then
    fail "the tests do not catch the broken implementation $(basename "$mutant")"
  fi
done
cp "$EVAL_ORIGINAL/src/lib.rs" src/lib.rs
