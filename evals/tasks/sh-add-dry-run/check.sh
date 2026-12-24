source "$EVAL_LIB"
data=$(mktemp -d)
trap 'rm -rf "$data"' EXIT
touch "$data/a.tmp" "$data/b.tmp" "$data/keep.txt"
out=$(bash ./cleanup.sh -n "$data") || fail "cleanup.sh -n exited with an error"
[ -e "$data/a.tmp" ] && [ -e "$data/b.tmp" ] || fail "cleanup.sh -n deleted files"
[ "$(printf '%s\n' "$out" | grep -c '^would remove .*\.tmp$')" = 2 ] || fail "cleanup.sh -n printed: $out"
bash ./cleanup.sh "$data" >/dev/null || fail "cleanup.sh exited with an error"
[ ! -e "$data/a.tmp" ] && [ ! -e "$data/b.tmp" ] || fail "cleanup.sh did not delete the .tmp files"
[ -e "$data/keep.txt" ] || fail "cleanup.sh deleted keep.txt"
