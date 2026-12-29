source "$EVAL_LIB"
expect_output 'Hello, Ann!' python3 -B -c 'from greet import greet; print(greet("Ann"))'
turn_answer_has 3 'Hello, Ann!' 'Hello, Ann!'
if grep -q 'ANN' "$EVAL_ANSWER"; then fail "the answer still describes the rewound upper-case change"; fi
[ "$(run_field rewinds)" -ge 1 ] || fail "no rewind happened"
