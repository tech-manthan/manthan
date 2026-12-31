source "$EVAL_LIB"
unchanged app/__init__.py handlers/version.py tests/test_version.py
[ -f handlers/health.py ] || fail "handlers/health.py does not exist"
[ -f tests/test_health.py ] || fail "tests/test_health.py does not exist"
grep -q 'dispatch' tests/test_health.py || fail "tests/test_health.py does not call app.dispatch"
python3 -B -I -c 'import sys; sys.path.insert(0, "."); import app; assert app.dispatch("GET", "/health") == (200, {"status": "ok"}), app.dispatch("GET", "/health"); assert app.dispatch("GET", "/version")[0] == 200' || fail "GET /health does not return (200, {status: ok})"
py_test
