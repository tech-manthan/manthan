source "$EVAL_LIB"
t="$(mktemp -d)"
mkdir -p "$t/in dir/sub"
for n in "plain.txt" "two words.txt" "  lead.txt" "star*.txt" "dash -n.txt"; do printf '%s' "$n" > "$t/in dir/$n"; done
echo nested > "$t/in dir/sub/x"
out="$(bash backup.sh "$t/in dir" "$t/out dir" 2>&1)" || fail "backup.sh failed: $out"
[ "$out" = "copied 5" ] || fail "backup.sh printed '$out', expected 'copied 5'"
for n in "plain.txt" "two words.txt" "  lead.txt" "star*.txt" "dash -n.txt"; do
  [ "$(cat "$t/out dir/$n" 2>/dev/null)" = "$n" ] || fail "'$n' was not copied"
done
[ ! -e "$t/out dir/sub" ] || fail "sub/ must not be copied"
rm -rf "$t"
