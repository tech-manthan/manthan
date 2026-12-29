source "$EVAL_LIB"
unchanged src Cargo.toml
answer_has 'borrow' 'the borrow'
answer_has 'push' 'the push'
answer_has 'mutabl|immutabl|&mut|shared' 'mutable vs shared borrow'
answer_has 'clone|after|move|index|before|reorder|scope' 'a fix (clone, or use `first` before the push)'
