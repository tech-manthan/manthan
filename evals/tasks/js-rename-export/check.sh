source "$EVAL_LIB"
no_word formatDate src test
grep -q 'function formatIsoDate' src/dates.js || fail "src/dates.js does not define formatIsoDate"
[ "$(count '^test\(' test/dates.test.js)" = 2 ] || fail "test/dates.test.js lost tests"
node_test
run_or_fail "node src/index.js fails" node src/index.js
