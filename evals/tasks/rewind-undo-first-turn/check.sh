  source "$EVAL_LIB"
  python3 -I -c '
import json
d = json.load(open("settings.json"))
assert d == {"theme": "light", "font_size": 14}, d
' || fail "settings.json must be the original with font_size 14"
  [ "$(run_field rewinds)" -ge 1 ] || fail "no rewind happened"
