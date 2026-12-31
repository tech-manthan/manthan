source "$EVAL_LIB"
unchanged ids.txt
[ -f plans.txt ] || fail "plans.txt was not written"
want=$'u2 bo@example.test free\nu1 ann@example.test team\nu3 cy@example.test enterprise'
got="$(sed -e 's/[[:space:]]*$//' plans.txt | grep -v '^$')"
[ "$got" = "$want" ] || fail "plans.txt says: $(echo $got)"
used_tool 'mcp__users__email_of'
used_tool 'mcp__billing__plan_for'
