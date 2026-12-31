source "$EVAL_LIB"
unchanged lib
answer_has '\bgamma_scan\b' 'gamma_scan'
if grep -Eq '\btiny\b' "$EVAL_ANSWER"; then fail "tiny is mostly docstring"; fi
