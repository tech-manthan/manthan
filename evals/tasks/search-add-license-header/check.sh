source "$EVAL_LIB"
unchanged vendor scripts src/README.md
n=0
while IFS= read -r f; do
  n=$((n+1))
  [ -f "$f" ] || fail "$f is missing"
  [ "$(head -n 1 "$f")" = "// SPDX-License-Identifier: MIT" ] || fail "$f does not start with the header"
  diff <(tail -n +2 "$f") "$EVAL_ORIGINAL/$f" >/dev/null || fail "$f changed beyond the header"
done < <(cd "$EVAL_ORIGINAL" && find src -name '*.js' | sort)
[ "$(find src -name '*.js' | wc -l | tr -d ' ')" = "$n" ] || fail "the number of .js files under src/ changed"
