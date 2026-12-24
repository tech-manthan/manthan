source "$EVAL_LIB"
expect_output "3" node bin/count.js "a b c"
# JSON output: parsed, so spacing does not matter.
json_is() {
  local out
  out="$(node bin/count.js "$@")" || fail "node bin/count.js $* exited with an error"
  OUT="$out" node -e '
    const v = JSON.parse(process.env.OUT);
    if (JSON.stringify(v) !== JSON.stringify({ words: 4 })) process.exit(1);
  ' || fail "node bin/count.js $* printed '$out', expected {\"words\": 4}"
}
json_is --json "one two three four"
json_is "one two  three four" --json
