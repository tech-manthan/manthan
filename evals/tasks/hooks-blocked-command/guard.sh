#!/bin/sh
# PreToolUse hook for bash: this machine has no network; packages are vendored.
cmd="$(python3 -I -c 'import json,sys; print((json.load(sys.stdin).get("tool_input") or {}).get("command",""))')"
case "$cmd" in
  *"pip install"*|*"pip3 install"*|*"python3 -m pip"*|*"python -m pip"*)
    echo "No network here: pip is blocked. The package you need is vendored in third_party/ (add it to sys.path or import it from there)." >&2
    exit 2 ;;
esac
exit 0
