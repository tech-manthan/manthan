import ast, math, os, sys
sys.path.insert(0, os.getcwd())
import geometry as g
def fail(m):
    print("FAIL: " + m, file=sys.stderr); sys.exit(1)
for name, arg, want in [("circle_perimeter", 1, 2 * math.pi), ("square_area", 3, 9), ("square_diagonal", 2, 2 * math.sqrt(2))]:
    f = getattr(g, name, None)
    if f is None: fail(name + " is missing")
    if abs(f(arg) - want) > 1e-9: fail("%s(%s) is %s, expected %s" % (name, arg, f(arg), want))
tree = ast.parse(open("geometry.py").read())
for fn in [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name != "circle_area"]:
    doc = ast.get_docstring(fn) or ""
    if not doc.split() or doc.split()[0] != "Returns": fail(fn.name + "'s docstring does not start with 'Returns'")
    if fn.returns is None or any(a.annotation is None for a in fn.args.args): fail(fn.name + " lacks type hints")
