#!/bin/sh
# PostToolUse hook: the project's line-length rule (79), reported back to the model.
path="$(python3 -I -c 'import json,sys; print((json.load(sys.stdin).get("tool_input") or {}).get("path",""))')"
case "$path" in *.py) ;; *) exit 0 ;; esac
[ -f "$path" ] || exit 0
long="$(awk 'length > 79 { printf "%s:%d is %d characters\n", FILENAME, NR, length }' "$path")"
[ -z "$long" ] && exit 0
python3 -I -c 'import json,sys; print(json.dumps({"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": "Line-length check failed (limit 79):\n" + sys.argv[1]}}))' "$long"
