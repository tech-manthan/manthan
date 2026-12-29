source "$EVAL_LIB"
unchanged tests
if grep -nE '^\s*_\s*=>' src/rules.rs >&2; then fail "a catch-all arm hides new variants in src/rules.rs"; fi
cargo_test
