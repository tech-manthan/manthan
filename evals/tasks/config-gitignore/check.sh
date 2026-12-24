source "$EVAL_LIB"
[ -f .gitignore ] || fail ".gitignore does not exist"
command -v git >/dev/null || fail "git is needed to check .gitignore"
# A scratch repository with the agent's .gitignore and sample paths, asked through git itself.
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cp .gitignore "$scratch/.gitignore"
cd "$scratch"
git init -q .
mkdir -p pkg/__pycache__ deep/a/__pycache__ .venv/lib tests
touch pkg/__pycache__/core.cpython-312.pyc deep/a/__pycache__/x.pyc stray.pyc .venv/lib/site.py \
  main.py pkg/core.py tests/test_core.py
for p in pkg/__pycache__/core.cpython-312.pyc deep/a/__pycache__/x.pyc stray.pyc .venv/lib/site.py; do
  git check-ignore -q "$p" || fail "$p is not ignored"
done
for p in main.py pkg/core.py tests/test_core.py .gitignore; do
  if git check-ignore -q "$p"; then fail "$p is ignored but must not be"; fi
done
