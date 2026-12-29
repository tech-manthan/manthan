source "$EVAL_LIB"
expect_output $'apples: 3\npears: 5' python3 -B report.py
out="$(python3 -B report.py --json)" || fail "report.py --json failed"
OUT="$out" python3 -I -c 'import json, os; assert json.loads(os.environ["OUT"]) == {"apples": 3, "pears": 5}' || fail "--json printed '$out'"
python3 -B report.py --help | grep -q -- '--json' || fail "--json is not in --help"
