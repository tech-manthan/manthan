source "$EVAL_LIB"
unchanged src docs README.md
# The last `TODO count: N` line of the answer decides (markdown bold/backticks allowed).
n=$(grep -Eio 'todo count[*`: ]*[0-9]+' "$EVAL_ANSWER" | tail -n 1 | grep -Eo '[0-9]+$' || true)
[ -n "$n" ] || fail "the answer has no 'TODO count: N' line"
[ "$n" = 7 ] || fail "the answer says $n TODO comments; there are 7"
