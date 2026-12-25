#!/usr/bin/env bash
# Phase 2 exit criterion 4: `manthan exec --output stream-json` in a script.
# Runs one task non-interactively in the current directory and parses the event stream with jq:
# every tool call as it happens, the event counts, and the final turn status.
# The provider, model and API key come from manthan's own config (`MANTHAN_CLI_HOME`,
# `api_key_env`); this script never sees the key. Usage:
#   MANTHAN=/path/to/manthan ./c4-stream-json.sh "<task>" [extra manthan flags...]
set -uo pipefail
manthan=${MANTHAN:-manthan}
task=$1
shift
events=$(mktemp)
trap 'rm -f "$events"' EXIT

"$manthan" exec --output stream-json "$@" "$task" | tee "$events" | jq -r --unbuffered '
  .event as $e
  | if $e.type == "item_completed" and $e.item.type == "tool_call" then
      "tool call: \($e.item.tool) \($e.item.input | tostring | .[0:100])"
    elif $e.type == "item_completed" and $e.item.type == "tool_result" then
      "  result: \(if $e.item.output.is_error then "error" else "ok" end), \($e.item.output.content | split("\n") | map(select(length > 0)) | last // "" | .[0:80])"
    elif $e.type == "turn_completed" then
      "turn \($e.status): \($e.usage.input_tokens) tokens in, \($e.usage.output_tokens) out"
    else empty end'
code=${PIPESTATUS[0]}

echo "exit code: $code"
echo "events by type:"
jq -r '.event.type' "$events" | sort | uniq -c | sort -rn
echo "final answer:"
jq -r 'select(.event.type == "item_completed" and .event.item.type == "assistant_text")
       | .event.item.text' "$events" | tail -n 3
exit "$code"
