  source "$EVAL_LIB"
  python3 -I -c '
import tomllib
d = tomllib.load(open("flags.toml", "rb"))["flags"]
assert d == {"new_checkout": True, "dark_mode": False, "beta_search": True}, d
assert list(d) == ["new_checkout", "dark_mode", "beta_search"], "order"
' || fail "flags.toml does not hold the production values in order"
  grep -q '# Off until the redesign ships.' flags.toml || fail "a comment was dropped"
  used_tool 'mcp__flags__flag_value'
