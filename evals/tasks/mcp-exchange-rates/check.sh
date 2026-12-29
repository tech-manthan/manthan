  source "$EVAL_LIB"
  python3 -I -c '
import json
d = json.load(open("prices.json"))
want = [{"sku": "A1", "eur": 10.0, "usd": 11.73}, {"sku": "B2", "eur": 3.99, "usd": 4.68}, {"sku": "C3", "eur": 120.5, "usd": 141.39}]
assert [(p["sku"], p["eur"], round(p.get("usd", -1), 2)) for p in d] == [(p["sku"], p["eur"], p["usd"]) for p in want], d
' || fail "prices.json does not have the right usd prices"
  used_tool 'mcp__fx__rate'
