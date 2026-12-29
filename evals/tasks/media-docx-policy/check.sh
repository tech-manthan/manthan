  source "$EVAL_LIB"
  unchanged docs
  python3 -B -I -c '
import sys; sys.path.insert(0, ".")
from policy import valid_password as v
cases = {"Abcdefgh1234": True, "abcdefgh1234": False, "ABCDEFGH1234": False, "Abcdefghijkl": False,
         "Abc1": False, "Abcdefgh123": False, "A" * 30 + "b1" * 16: True, "A" + "b1" * 32: False,
         "Abcdefgh 1234": False, "Zyxwvuts9876": True}
bad = [(p, w) for p, w in cases.items() if v(p) is not w]
assert not bad, bad
' || fail "valid_password does not follow the policy"
