import contextlib, io, os, sys, tempfile
sys.path.insert(0, os.getcwd())
import todo
def fail(m):
    print("FAIL: " + m, file=sys.stderr); sys.exit(1)
def run(*args):
    out = io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
        code = todo.main(list(args))
    return code, out.getvalue()
with tempfile.TemporaryDirectory() as d:
    cwd = os.getcwd(); os.chdir(d)
    try:
        for t in ["buy milk", "call bob", "pay rent"]:
            run("add", *t.split())
        if run("done", "2")[0] != 0: fail("done 2 failed")
        code, out = run("list")
        if out != "1. [ ] buy milk\n2. [x] call bob\n3. [ ] pay rent\n": fail("list after done 2 printed %r" % out)
        code, out = run("list", "--open")
        if "call bob" in out or "buy milk" not in out or "pay rent" not in out: fail("list --open printed %r" % out)
        if run("done", "9")[0] == 0: fail("done 9 of 3 tasks must fail")
        run("clear")
        code, out = run("list")
        if out != "1. [ ] buy milk\n2. [ ] pay rent\n": fail("list after clear printed %r" % out)
    finally:
        os.chdir(cwd)
