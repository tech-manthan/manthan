source "$EVAL_LIB"
unchanged errors
[ -f ERRORS.md ] || fail "ERRORS.md was not written"
python3 -I "$EVAL_TASK_DIR/verify.py" ERRORS.md
