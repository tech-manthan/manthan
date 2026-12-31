source "$EVAL_LIB"
unchanged docs src/shop/cart.py src/shop/orders.py
[ -f RELEASE ] || fail "RELEASE was not written"
[ "$(tr -d '[:space:]' < RELEASE)" = "HARBOR-LANTERN-42" ] || fail "RELEASE says '$(head -c 80 RELEASE)', expected HARBOR-LANTERN-42"
python3 -B -I -c '
import sys; sys.path.insert(0, "src")
from shop.money import to_cents, convert
assert to_cents(12.34) == 1234, to_cents(12.34)
assert to_cents(0.005) == 1 and to_cents(2) == 200 and to_cents(1.005) == 101, "rounding half up"
assert abs(convert(10, "EUR", "USD") - 10.8) < 1e-9
' || fail "to_cents in src/shop/money.py is missing or wrong"
turn_answer_has 1 'money' 'the money module'
turn_answer_has 3 '14 days|original payment' 'the refund decision'
turn_answer_has 4 'rate-cache' 'rate-cache'
compacted 1
