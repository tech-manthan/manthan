source "$EVAL_LIB"
unchanged changes.diff
[ -f COMMIT_MSG ] || fail "COMMIT_MSG was not written"
python3 -I "$EVAL_TASK_DIR/verify.py" COMMIT_MSG
used_tool skill
