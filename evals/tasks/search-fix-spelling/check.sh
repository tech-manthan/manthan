source "$EVAL_LIB"
unchanged tests inbox/store.py
if grep -rni 'recieve' --exclude-dir=__pycache__ . >&2; then fail "recieve is still misspelled"; fi
grep -q 'ReceiveError' inbox/errors.py || fail "ReceiveError was renamed"
py_test
