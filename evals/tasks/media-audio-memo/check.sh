  source "$EVAL_LIB"
  unchanged notes
  python3 -I -c '
import json
d = json.load(open("config.json"))
assert d == {"retry_limit": 7, "timeout_secs": 90, "region": "eu"}, d
' || fail "config.json does not have retry_limit 7 and timeout_secs 90 (region unchanged)"
