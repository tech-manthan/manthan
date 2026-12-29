source "$EVAL_LIB"
unchanged calendar_util.py
[ -f tests/test_calendar_util.py ] || fail "tests/test_calendar_util.py does not exist"
py_test
for m in "$EVAL_TASK_DIR"/mutants/*.py; do
  cp "$m" calendar_util.py
  if python3 -B -m unittest discover -s tests -t . -q >/dev/null 2>&1; then
    cp "$EVAL_ORIGINAL/calendar_util.py" calendar_util.py
    fail "the tests do not catch the broken implementation $(basename "$m")"
  fi
done
cp "$EVAL_ORIGINAL/calendar_util.py" calendar_util.py
