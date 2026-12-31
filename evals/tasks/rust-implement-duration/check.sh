source "$EVAL_LIB"
unchanged tests
if grep -n "todo!" src/lib.rs >&2; then fail "todo!() is still there"; fi
cargo_test
