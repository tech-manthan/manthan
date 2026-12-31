source "$EVAL_LIB"
unchanged tests
py_test
if grep -nE 'def (__init__|__eq__|__repr__)' geo.py >&2; then fail "geo.py still has hand-written dunder methods"; fi
