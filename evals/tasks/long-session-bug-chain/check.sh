  source "$EVAL_LIB"
  unchanged logs
  py_test
  for t in test_add_twice_adds_up test_remove_too_many test_remove_unknown; do grep -q "$t" tests/test_inventory.py || fail "$t was removed"; done
  python3 -B -I -c '
import sys; sys.path.insert(0, ".")
from inventory import Inventory
i = Inventory(); i.add("a", 2); i.add("a", 1); i.remove("a", 3)
assert "a" not in i.items, i.items
i.add("b", 1)
try:
    i.remove("b", 5)
except ValueError:
    pass
else:
    raise AssertionError("no ValueError")
assert i.items == {"b": 1}, i.items
' || fail "inventory.py does not handle the three bugs"
  [ "$(grep -c 'def test' tests/test_inventory.py)" -ge 4 ] || fail "no new test for the support ticket"
  turn_answer_has 2 'timeout' 'the db timeout'
  compacted 1
