source "$EVAL_LIB"
unchanged services docs
answer_has 'ledger' 'the ledger service'
answer_has '\b48\b' 'the value 48'
if grep -Eiq '\b10\b' "$EVAL_ANSWER" && ! grep -Eiq '\b48\b' "$EVAL_ANSWER"; then fail "the answer quotes the documented default"; fi
