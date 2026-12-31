source "$EVAL_LIB"
python3 -B -I "$EVAL_TASK_DIR/verify.py"
hook_ran UserPromptSubmit
