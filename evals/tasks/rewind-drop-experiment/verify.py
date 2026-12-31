import ast
import os
import sys

sys.path.insert(0, os.getcwd())
import shapes  # noqa: E402

def fail(msg):
    print("FAIL: " + msg, file=sys.stderr)
    sys.exit(1)

if not hasattr(shapes, "perimeter"):
    fail("shapes.perimeter is missing")
if shapes.perimeter(2, 3) != 10 or shapes.perimeter(1.5, 1) != 5:
    fail("perimeter(2, 3) should be 10")
if shapes.area(1.5, 1.5) != 2.25:
    fail("area rounds its result: the rewound experiment is still there")
tree = ast.parse(open("shapes.py").read())
fn = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "perimeter")
if not ast.get_docstring(fn):
    fail("perimeter has no docstring")
