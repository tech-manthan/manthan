  source "$EVAL_LIB"
  unchanged app lib tests
  [ -f callers.txt ] || fail "callers.txt was not written"
  got="$(sed -e 's/[[:space:]]*$//' -e 's|^\./||' callers.txt | grep -v '^$' | sort)"
  want='app/m02_maple.py
app/m07_iris.py
app/m11_delta.py
app/m15_juniper.py'
  [ "$got" = "$want" ] || fail "callers.txt lists: $(echo $got)"
