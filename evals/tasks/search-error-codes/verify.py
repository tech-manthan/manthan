import re, sys
want = [('E101', 'user not found'), ('E102', 'password too short'), ('E205', 'card declined'), ('E206', 'card expired'), ('E310', 'item out of stock'), ('E404', 'page missing')]
rows = []
for line in open(sys.argv[1], encoding="utf-8"):
    cells = [c.strip() for c in line.strip().strip("|").split("|")]
    if len(cells) == 2 and re.fullmatch(r"E\d{3}", cells[0]):
        rows.append((cells[0], cells[1].strip("`").lower()))
if rows != want:
    print("FAIL: ERRORS.md rows are %r" % rows, file=sys.stderr)
    sys.exit(1)
if not re.search(r"^\|\s*Code\s*\|\s*Meaning\s*\|", open(sys.argv[1]).read(), re.M):
    print("FAIL: no `| Code | Meaning |` header", file=sys.stderr)
    sys.exit(1)
