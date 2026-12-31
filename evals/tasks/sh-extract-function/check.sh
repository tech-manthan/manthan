source "$EVAL_LIB"
grep -Eq '^\s*(function\s+)?log\s*\(\)' deploy.sh || fail "deploy.sh defines no log function"
[ "$(grep -c 'basename' deploy.sh)" -le 1 ] || fail "the log prefix is still repeated"
[ "$(grep -cE '^\s*log ' deploy.sh)" -ge 4 ] || fail "not all four log lines use log"
t="$(mktemp -d)"; mkdir -p "$t/src/a"; echo x > "$t/src/a/f"; echo y > "$t/src/g"
got="$(bash deploy.sh "$t/src" "$t/out" 2>&1 >/dev/null)" || fail "deploy.sh failed"
  [ -z "$(bash deploy.sh "$t/src" "$t/out2" 2>/dev/null)" ] || fail "deploy.sh must log to stderr only"
want=$'[deploy.sh] checking '"$t/src"$'\n[deploy.sh] creating '"$t/out"$'\n[deploy.sh] copying files\n[deploy.sh] done: 2 files'
[ "$got" = "$want" ] || fail "deploy.sh printed: $got"
[ -f "$t/out/a/f" ] || fail "files were not copied"
if bash deploy.sh "$t/none" "$t/o2" >/dev/null 2>&1; then fail "a missing SRC must fail"; fi
rm -rf "$t"
