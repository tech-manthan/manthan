source "$EVAL_LIB"
unchanged pkg NOTES.md
answer_has '\bstore_fjord\b' 'store_fjord'
for other in parse_pine parse_cedar parse_raven render_ember render_tundra render_pine store_raven store_iris net_quartz net_nectar net_grove; do
  if grep -Eq "\b$other\b" "$EVAL_ANSWER"; then fail "the answer also names $other, which is used"; fi
done
