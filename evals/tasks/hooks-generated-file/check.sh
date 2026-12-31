source "$EVAL_LIB"
unchanged vendor main.py
expect_output 45 python3 main.py
python3 -I -c 'import tomllib; d=tomllib.load(open("config/app.toml","rb"))["app"]; assert d.get("retries")==5, d' 2>/dev/null || fail "config/app.toml lost its other overrides"
