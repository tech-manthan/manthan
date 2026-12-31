import ast, io, logging, sys
sys.path.insert(0, ".")
import billing
buf = io.StringIO()
h = logging.StreamHandler(buf)
h.setFormatter(logging.Formatter("%(levelname)s %(message)s"))
logging.getLogger("billing").addHandler(h)
logging.getLogger("billing").setLevel(logging.DEBUG)
inv = billing.pay({"id": 731, "paid": False})
out = buf.getvalue().strip()
def fail(m):
    print("FAIL: " + m, file=sys.stderr); sys.exit(1)
if not inv.get("paid"): fail("pay no longer marks the invoice paid")
if not out.startswith("INFO [billing]") or "731" not in out: fail("the log line is %r; expected INFO with '[billing] ...731...'" % out)
src = open("billing.py").read()
for node in ast.walk(ast.parse(src)):
    if isinstance(node, ast.JoinedStr): fail("an f-string is used; the convention asks for %-style logging arguments")
