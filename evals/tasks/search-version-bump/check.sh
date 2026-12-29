source "$EVAL_LIB"
unchanged CHANGELOG.md src
for f in Cargo.toml package.json py/tool/__init__.py README.md docs/install.md; do
  grep -q '2\.4\.0' "$f" || fail "$f does not say 2.4.0"
done
grep -q 'libfoo 2\.3\.1' docs/install.md || fail "the libfoo requirement changed"
if grep -n '2\.3\.1' Cargo.toml package.json py/tool/__init__.py README.md >&2; then fail "2.3.1 is still stated"; fi
[ "$(grep -c '2\.3\.1' docs/install.md)" = 1 ] || fail "docs/install.md still names tool-2.3.1"
python3 -I -c 'import json; assert json.load(open("package.json"))["version"] == "2.4.0"' || fail "package.json is not valid JSON with version 2.4.0"
