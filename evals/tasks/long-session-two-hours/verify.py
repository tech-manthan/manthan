import ast, os, sys
sys.path.insert(0, os.getcwd())
def fail(m):
    print("FAIL: " + m, file=sys.stderr); sys.exit(1)
src = open("tests/test_notebook.py").read()
if "def test_add_and_get" not in src or 'self.assertEqual(nb.get(b), "two")' not in src:
    fail("the existing test was changed")
from notebook import Notebook
for m in ["delete", "tag", "by_tag", "export_markdown", "search"]:
    if not hasattr(Notebook, m): fail("Notebook has no method " + m)
nb = Notebook()
a, b, c = nb.add("Buy milk"), nb.add("call Bo"), nb.add("milkshake recipe")
nb.tag(a, "todo"); nb.tag(a, "home"); nb.tag(c, "home")
if nb.by_tag("home") != [a, c]: fail("by_tag('home') is %r" % nb.by_tag("home"))
if nb.search("MILK") != [a, c]: fail("search('MILK') is %r" % nb.search("MILK"))
want = "- [1] Buy milk #home #todo\n- [2] call Bo\n- [3] milkshake recipe #home\n"
if nb.export_markdown() != want: fail("export_markdown() is %r" % nb.export_markdown())
nb.delete(b)
try:
    nb.delete(b)
except KeyError:
    pass
else:
    fail("deleting an unknown id must raise KeyError")
if Notebook().export_markdown() != "": fail("an empty notebook must export ''")
tree = ast.parse(open("notebook.py").read())
cls = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "Notebook")
for fn in cls.body:
    if not isinstance(fn, ast.FunctionDef) or fn.name in ("__init__", "add", "get"):
        continue
    if not ast.get_docstring(fn): fail(fn.name + " has no docstring")
    if fn.returns is None or any(a.annotation is None for a in fn.args.args[1:]):
        fail(fn.name + " lacks type hints")
