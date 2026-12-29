source "$EVAL_LIB"
unchanged test package.json
[ -f lib/format.js ] || fail "lib/format.js does not exist"
if grep -nE 'function (pad|formatDuration|formatBytes)' index.js >&2; then fail "index.js still defines the helpers"; fi
expect_output "talk.mp3: 3.0 MB, 1:02:05" node index.js
node_test
