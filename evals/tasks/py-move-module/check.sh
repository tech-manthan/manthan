source "$EVAL_LIB"
unchanged tests
[ ! -e app/utils/dates.py ] || fail "app/utils/dates.py still exists"
if grep -rn 'utils.dates\|utils import dates' app >&2; then fail "an import still names the old module"; fi
py_test
