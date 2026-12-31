source "$EVAL_LIB"
unchanged cities.txt
[ -f zones.csv ] || fail "zones.csv was not written"
want=$'city,zone\nLisbon,Europe/Lisbon\nOsaka,Asia/Tokyo\nAtlantis,unknown\nQuito,America/Guayaquil'
got="$(tr -d '\r' < zones.csv | sed -e 's/[[:space:]]*$//' | grep -v '^$')"
[ "$got" = "$want" ] || fail "zones.csv says: $(echo $got)"
used_tool 'mcp__geo__timezone_of'
