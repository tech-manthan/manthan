#!/bin/sh
# Stop hook: the team does not stop with failing tests.
input="$(cat)"
active="$(printf '%s' "$input" | python3 -I -c 'import json,sys; print(json.load(sys.stdin).get("stop_hook_active", False))')"
[ "$active" = "True" ] && exit 0
if ! out="$(python3 -B -m unittest discover -s tests -t . -q 2>&1)"; then
  python3 -I -c 'import json,sys; print(json.dumps({"decision": "block", "reason": "The tests fail; fix them before you finish:\n" + sys.argv[1][-1500:]}))' "$out"
fi
exit 0
