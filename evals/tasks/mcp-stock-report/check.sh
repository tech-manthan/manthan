source "$EVAL_LIB"
unchanged orders.txt
[ -f stock.txt ] || fail "stock.txt was not written"
want=$'KB-104: 37\nMS-220: 0\nHD-007: 512'
got="$(sed -e 's/[[:space:]]*$//' stock.txt | grep -v '^$')"
[ "$got" = "$want" ] || fail "stock.txt says '$got', expected '$want'"
used_tool 'mcp__inventory__stock_level'
