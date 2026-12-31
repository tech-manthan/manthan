source "$EVAL_LIB"
unchanged dist
[ -f MANIFEST.txt ] || fail "MANIFEST.txt was not written"
want="$(python3 -I "$EVAL_TASK_DIR/manifest.py" dist)"
[ "$(cat MANIFEST.txt)" = "$want" ] || fail "MANIFEST.txt is not the script's output"
