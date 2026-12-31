source "$EVAL_LIB"
want=$'# Notes\n\n- buy milk\n- call the plumber\n- renew passport\n- water the plants'
got="$(sed -e 's/[[:space:]]*$//' notes.md)"
got="$(printf '%s' "$got" | sed -e :a -e '/^\n*$/{$d;N;ba' -e '}')"
[ "$got" = "$want" ] || fail "notes.md is: $(echo $got)"
[ "$(run_field rewinds)" -ge 1 ] || fail "no rewind happened"
