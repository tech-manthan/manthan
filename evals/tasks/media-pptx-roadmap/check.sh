source "$EVAL_LIB"
unchanged docs README.md
answer_has 'Q3' 'Q3'
answer_has 'Priya' 'the owner Priya'
if grep -Eq '\bQ2\b' "$EVAL_ANSWER" && ! grep -Eqi 'moved|slipped|from Q2|was Q2' "$EVAL_ANSWER"; then fail "the answer gives the old Q2 date"; fi
