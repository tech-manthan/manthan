source "$EVAL_LIB"
unchanged docs
python3 -B -I "$EVAL_TASK_DIR/verify.py"
turn_answer_has 2 'Entry 32|32' 'entry 32'
turn_answer_has 4 'Lena' 'Lena'
compacted 1
