source "$EVAL_LIB"
no_word calc_total src tests
grep -q 'pub fn compute_total' src/lib.rs || fail "src/lib.rs does not define compute_total"
[ "$(count '#\[test\]' tests/total.rs)" = 3 ] || fail "tests/total.rs lost tests"
cargo_test
