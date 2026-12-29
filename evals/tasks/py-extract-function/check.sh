source "$EVAL_LIB"
unchanged tests
py_test
n="$(grep -c 'fullmatch' accounts.py || true)"
[ "$n" -le 1 ] || fail "the email check still appears $n times in accounts.py"
[ "$(grep -c 'normalize_email(' accounts.py)" -ge 4 ] || fail "signup, change_email and invite must all call normalize_email"
