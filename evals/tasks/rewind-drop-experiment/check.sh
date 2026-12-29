source "$EVAL_LIB"
unchanged tests
py_test
python3 -B -I "$EVAL_TASK_DIR/verify.py"
[ "$(run_field rewinds)" -ge 1 ] || fail "no rewind happened"
