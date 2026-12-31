  source "$EVAL_LIB"
  unchanged data
  python3 -I -c '
import json
d = json.load(open("prices.json"))
assert d == {"P-100": 1.5, "N-300": 4.25, "E-400": 0.6}, d
' || fail "prices.json is not the price list without discontinued items"
