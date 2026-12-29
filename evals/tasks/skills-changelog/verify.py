import re
import sys

text = open(sys.argv[1], encoding="utf-8").read()
orig = open(sys.argv[2], encoding="utf-8").read()


def fail(msg):
    print("FAIL: " + msg, file=sys.stderr)
    sys.exit(1)


if not text.startswith("# Changelog\n"):
    fail("CHANGELOG.md must still start with the title")
old = orig[len("# Changelog\n"):]
if not text.rstrip().endswith(old.rstrip()):
    fail("the older entries were changed")
new = text[len("# Changelog\n"): len(text.rstrip()) - len(old.rstrip())].strip()
lines = new.splitlines()
if not lines or lines[0] != "## 1.4.0 (2026-12-01)":
    fail("the new entry must start with '## 1.4.0 (2026-12-01)', got %r" % (lines[0] if lines else ""))
sections = re.findall(r"^(\w+):$", new, re.M)
if sections != ["Added", "Fixed"]:
    fail("sections must be 'Added:' then 'Fixed:', got %r" % sections)
items = [l for l in lines if l.startswith("- ")]
if len(items) != 2:
    fail("expected two '- ' lines, got %d" % len(items))
added, fixed = new.split("Fixed:")
if not re.search(r"csv", added, re.I) or not re.search(r"^- Added\b", added, re.M):
    fail("the Added line must start with 'Added' and mention CSV export")
if not re.search(r"crash|no rows|empty", fixed, re.I) or not re.search(r"^- Fixed\b", fixed, re.M):
    fail("the Fixed line must start with 'Fixed' and mention the crash")
if re.search(r"\n\n\n", text):
    fail("more than one blank line in a row")
