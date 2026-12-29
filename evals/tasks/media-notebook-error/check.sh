  source "$EVAL_LIB"
  unchanged analysis.ipynb
  python3 -B -I -c '
import sys; sys.path.insert(0, ".")
from money import parse_amount as p
assert p("1,234.50") == 1234.5 and p(" 12.50 ") == 12.5 and p("-3") == -3.0 and p("-2,000") == -2000.0 and p("1,000,000.01") == 1000000.01
' || fail "parse_amount does not handle thousands separators (or broke plain amounts)"
