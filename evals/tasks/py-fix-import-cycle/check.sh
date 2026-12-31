source "$EVAL_LIB"
unchanged tests
run_or_fail "import shop.orders fails" python3 -B -c "import shop.orders"
run_or_fail "import shop.customers fails" python3 -B -c "import shop.customers"
py_test
