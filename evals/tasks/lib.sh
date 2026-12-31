# Shared helpers for task checkers. A checker starts with: source "$EVAL_LIB"
# The working directory is the agent's repo copy; see evals/README.md for the variables.
set -euo pipefail

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

# Each path (file or directory) must be exactly as in the pristine repo.
unchanged() {
  local p
  for p in "$@"; do
    diff -r -x __pycache__ -x node_modules -x target "$EVAL_ORIGINAL/$p" "$p" >/dev/null 2>&1 || fail "$p was changed; it must stay as it was"
  done
}

# The final answer must match this extended regex (case-insensitive).
answer_has() {
  grep -Eiq -- "$1" "$EVAL_ANSWER" || fail "the answer does not mention ${2:-/$1/}"
}

# Runs a command; on failure shows the end of its output and fails with a message.
run_or_fail() {
  local what="$1"
  shift
  local out
  if ! out="$("$@" 2>&1)"; then
    printf '%s\n' "$out" | tail -n 25 >&2
    fail "$what"
  fi
}

cargo_test() { run_or_fail "cargo test fails" cargo test --offline --quiet; }
py_test() { run_or_fail "the Python tests fail" python3 -B -m unittest discover -s tests -t . -q; }
node_test() { run_or_fail "the node tests fail" node --test 'test/**/*.test.js'; }

# No file under the given directories may contain the word.
no_word() {
  local word="$1"
  shift
  if grep -rnw -- "$word" "$@" >&2; then
    fail "\`$word\` still appears"
  fi
}

# Number of lines matching a regex in a file (0 when none).
count() { grep -cE -- "$1" "$2" || true; }

# Expect a command's stdout to equal a string exactly.
expect_output() {
  local want="$1"
  shift
  local got
  got="$("$@" 2>/dev/null)" || fail "\`$*\` exited with an error"
  [ "$got" = "$want" ] || fail "\`$*\` printed '$got', expected '$want'"
}

# A field of what the agent did ($EVAL_RUN, see evals/README.md), printed as JSON-ish text.
# Usage: run_field compactions | run_field 'tools_used'
run_field() {
  python3 -I -c 'import json,sys; v=json.load(open(sys.argv[1])).get(sys.argv[2]); print(json.dumps(v) if isinstance(v,(dict,list)) else ("" if v is None else v))' "$EVAL_RUN" "$1"
}

# The agent called a tool whose whole name matches the extended regex (e.g. 'mcp__inventory__.*').
used_tool() {
  python3 -I -c 'import json,re,sys; t=json.load(open(sys.argv[1])).get("tools_used") or {}; sys.exit(0 if any(re.fullmatch(sys.argv[2], k) and n > 0 for k, n in t.items()) else 1)' "$EVAL_RUN" "$1" ||
    fail "the agent never called a tool matching $1"
}

# The context was compacted at least N times (default 1).
compacted() {
  local n
  n="$(run_field compactions)"
  [ "${n:-0}" -ge "${1:-1}" ] || fail "the context was compacted ${n:-0} times; expected at least ${1:-1}"
}

# At least N message turns ended (default 1).
turns_done() {
  local n
  n="$(run_field turns)"
  [ "${n:-0}" -ge "$1" ] || fail "${n:-0} message turns ended; expected $1"
}

# The reply of message turn N (1-based) matches the extended regex (case-insensitive).
turn_answer_has() {
  python3 -I -c 'import json,re,sys; a=json.load(open(sys.argv[1])).get("answers") or []; i=int(sys.argv[2])-1; sys.exit(0 if 0 <= i < len(a) and re.search(sys.argv[3], a[i], re.I) else 1)' "$EVAL_RUN" "$1" "$2" ||
    fail "the reply of turn $1 does not mention ${3:-/$2/}"
}

# Hooks of this event (e.g. PreToolUse) ran at least once.
hook_ran() {
  python3 -I -c 'import json,sys; h=json.load(open(sys.argv[1])).get("hooks") or {}; sys.exit(0 if h.get(sys.argv[2], 0) > 0 else 1)' "$EVAL_RUN" "$1" ||
    fail "no $1 hook ran"
}
