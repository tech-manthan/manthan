source "$EVAL_LIB"
unchanged logs
[ -f failures.txt ] || fail "failures.txt was not written"
want="$(for w in 1 2 3 4; do echo "week$w: $(grep -c FAILED "$EVAL_ORIGINAL/logs/week$w.log")"; done)"
got="$(sed -e 's/[[:space:]]*$//' failures.txt | grep -v '^$')"
[ "$got" = "$want" ] || fail "failures.txt says: $(echo $got); expected: $(echo $want)"
compacted 1
