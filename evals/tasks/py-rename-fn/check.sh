source "$EVAL_LIB"
no_word get_user_name --include='*.py' .
grep -q '^def fetch_user_name' users.py || fail "users.py does not define fetch_user_name"
[ "$(count '    def test_' tests/test_users.py)" = 4 ] || fail "tests/test_users.py lost tests"
py_test
