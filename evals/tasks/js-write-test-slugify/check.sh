source "$EVAL_LIB"
unchanged src
[ -f test/slugify.test.js ] || fail "test/slugify.test.js does not exist"
node_test
for m in "$EVAL_TASK_DIR"/mutants/*.js; do
  cp "$m" src/slugify.js
  if node --test 'test/**/*.test.js' >/dev/null 2>&1; then
    cp "$EVAL_ORIGINAL/src/slugify.js" src/slugify.js
    fail "the tests do not catch the broken implementation $(basename "$m")"
  fi
done
cp "$EVAL_ORIGINAL/src/slugify.js" src/slugify.js
