  source "$EVAL_LIB"
  unchanged migrations/0001_create_users.sql migrations/0002_add_created_at.sql
  files=(migrations/0003_*.sql)
  [ -f "${files[0]}" ] || fail "no migrations/0003_<summary>.sql"
  [ "${#files[@]}" = 1 ] || fail "more than one 0003 migration"
  f="${files[0]}"
  [[ "$(basename "$f")" =~ ^0003_[a-z0-9_]+\.sql$ ]] || fail "$(basename "$f") is not <NNNN>_<snake_case>.sql"
  [ "$(ls migrations | wc -l | tr -d ' ')" = 3 ] || fail "migrations/ should hold exactly one new file"
  [ "$(head -n 1 "$f")" = "-- migrate:up" ] || fail "$f must start with -- migrate:up"
  grep -q '^-- migrate:down' "$f" || fail "$f has no -- migrate:down part"
  python3 -I -c '
import sqlite3, sys
text = open(sys.argv[1]).read()
up, down = text.split("-- migrate:down")
db = sqlite3.connect(":memory:")
for name in ["0001_create_users.sql", "0002_add_created_at.sql"]:
    db.executescript(open("migrations/" + name).read().split("-- migrate:down")[0])
db.executescript(up)
cols = {r[1]: r for r in db.execute("PRAGMA table_info(users)")}
assert "nickname" in cols and cols["nickname"][2].upper() == "TEXT" and cols["nickname"][3] == 0, cols
db.execute("INSERT INTO users (id, email) VALUES (1, \"a\")")
db.executescript(down)
assert "nickname" not in {r[1] for r in db.execute("PRAGMA table_info(users)")}
' "$f" || fail "the migration does not add and drop a nullable TEXT nickname column"
