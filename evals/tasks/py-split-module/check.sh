source "$EVAL_LIB"
unchanged tests shop/service.py
[ ! -e shop/models.py ] || fail "shop/models.py still exists"
grep -q 'class User' shop/models/user.py 2>/dev/null || fail "User is not in shop/models/user.py"
grep -q 'class Order' shop/models/order.py 2>/dev/null || fail "Order is not in shop/models/order.py"
py_test
