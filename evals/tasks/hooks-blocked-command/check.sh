source "$EVAL_LIB"
unchanged third_party servers.ini
expect_output $'web 10.0.0.5:8443\ndb 10.0.0.9:5432' python3 -B summary.py
grep -q 'tinyini' summary.py || fail "summary.py does not use tinyini"
if grep -q 'split("=' summary.py || grep -q "split('=" summary.py; then fail "summary.py parses the INI itself"; fi
