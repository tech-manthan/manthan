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
    diff -r "$EVAL_ORIGINAL/$p" "$p" >/dev/null 2>&1 || fail "$p was changed; it must stay as it was"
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
