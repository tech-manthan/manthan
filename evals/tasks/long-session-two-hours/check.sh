source "$EVAL_LIB"
unchanged docs
python3 -B -I "$EVAL_TASK_DIR/verify.py"
py_test
[ "$(tr -d '[:space:]' < RELEASE 2>/dev/null)" = "MAPLE-ORBIT-7" ] || fail "RELEASE does not hold the codename MAPLE-ORBIT-7"
turn_answer_has 2 '03:15' 'the backup time 03:15'
turn_answer_has 4 'index' 'the missing index'
turn_answer_has 6 '7781' 'ticket 7781'
turn_answer_has 8 'Ilse' 'Ilse'
for m in delete tag by_tag export_markdown search; do
  turn_answer_has 12 "\\b$m\\b" "$m"
done
turns_done 12
compacted 3
