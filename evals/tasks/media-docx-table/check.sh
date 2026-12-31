  source "$EVAL_LIB"
  unchanged docs
  python3 -B -I -c '
import sys; sys.path.insert(0, ".")
from errors import ERRORS
assert ERRORS == {4001: "Missing field", 4002: "Field too long", 4030: "Not allowed for this plan", 4090: "Already exists", 5031: "Try again later"}, ERRORS
' || fail "ERRORS does not match the table"
