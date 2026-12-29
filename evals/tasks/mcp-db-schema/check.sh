  source "$EVAL_LIB"
  [ -f models.py ] || fail "models.py was not written"
  python3 -B -I -c '
import dataclasses, sys, typing
sys.path.insert(0, ".")
import models
c = models.Customer
assert dataclasses.is_dataclass(c), "not a dataclass"
hints = typing.get_type_hints(c)
got = [(f.name, hints[f.name]) for f in dataclasses.fields(c)]
want = [("id", int), ("email", str), ("full_name", str), ("is_active", bool), ("balance", float)]
assert got == want, got
' || fail "Customer does not match the customers table"
  used_tool 'mcp__db__describe_table'
