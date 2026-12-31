  source "$EVAL_LIB"
  unchanged src docs
  [ -f owners.txt ] || fail "owners.txt was not written"
  got="$(sed -e 's/[[:space:]]*$//' owners.txt | grep -v '^$')"
  want='ana: 9
ben: 7
chloe: 5
dev: 9'
  [ "$got" = "$want" ] || fail "owners.txt says: $(echo $got); expected: $(echo $want)"
