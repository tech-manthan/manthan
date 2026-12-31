source "$EVAL_LIB"
unchanged test
node_test
expect_output $'apples\nbread\ncoffee' node cli.js test/notes.json
if node cli.js nope.json >/dev/null 2>&1; then fail "node cli.js on a missing file must exit with an error"; fi
