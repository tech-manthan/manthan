source "$EVAL_LIB"
unchanged docs
[ ! -e tasks.json ] || fail "a tasks.json was left behind"
python3 -B -I "$EVAL_TASK_DIR/verify.py"
[ -f tests/test_todo.py ] || fail "tests/test_todo.py does not exist"
run_or_fail "the tests in tests/test_todo.py fail" python3 -B -m unittest discover -s tests -t . -q
[ ! -e tasks.json ] || fail "the tests left a tasks.json behind"
turn_answer_has 4 'Entry 27|27' 'entry 27'
compacted 1
