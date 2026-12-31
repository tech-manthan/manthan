source "$EVAL_LIB"
py_test
python3 -B -I -c 'import sys; sys.path.insert(0, "."); from stats import mean, spread; assert mean([]) == 0.0 and mean([2, 4]) == 3 and spread([1, 5]) == 4' || fail "mean([]) must return 0.0"
grep -Eq 'mean\(\[\]\)' tests/test_stats.py || fail "no test calls mean([])"
[ "$(grep -c 'def test' tests/test_stats.py)" -ge 3 ] || fail "the existing tests must stay"
used_tool 'mcp__tracker__get_issue'
