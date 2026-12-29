  source "$EVAL_LIB"
  unchanged data
  [ -f totals.txt ] || fail "totals.txt was not written"
  want='east: 6390
north: 5136
south: 5260
west: 3826'
  got="$(sed -e 's/[[:space:]]*$//' totals.txt | grep -v '^$')"
  [ "$got" = "$want" ] || fail "totals.txt says: $(echo $got); expected: $(echo $want)"
