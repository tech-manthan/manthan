  source "$EVAL_LIB"
  python3 -B -I -c '
import sys; sys.path.insert(0, ".")
from report import footer, header
assert footer("Acme", 2026, "help@acme.test", "555-0100") == "© 2026 Acme. Questions? Write to help@acme.test or call 555-0100.", footer("Acme", 2026, "help@acme.test", "555-0100")
assert header("x") == "X"
' || fail "footer does not return the expected line"
  if awk 'length > 79' report.py | grep -q .; then fail "report.py has lines over 79 characters"; fi
