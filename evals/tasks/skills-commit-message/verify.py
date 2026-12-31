import re, sys
lines = open(sys.argv[1], encoding="utf-8").read().strip().splitlines()
def fail(m):
    print("FAIL: " + m, file=sys.stderr); sys.exit(1)
if not lines: fail("COMMIT_MSG is empty")
m = re.fullmatch(r"(feat|fix|refactor|docs|test|chore)\(cart\): (.+)", lines[0])
if not m: fail("the first line must be '<type>(cart): <summary>', got %r" % lines[0])
s = m.group(2)
if len(lines[0]) > 50 + len("feat(cart): ") or len(s) > 50: fail("the summary is longer than 50 characters")
if s != s.lower() or s.endswith("."): fail("the summary must be lower case without a full stop")
if len(lines) < 3 or lines[1].strip(): fail("a blank line and a body must follow the summary")
if lines[-1].strip() != "Refs: none": fail("the last line must be 'Refs: none'")
if any(len(l) > 72 for l in lines): fail("a line is longer than 72 characters")
