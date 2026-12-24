source "$EVAL_LIB"
unchanged src Cargo.toml
answer_has 'words\.len\(\)|len\(\)' "the indexing expression (words.len())"
answer_has 'out of bounds|out-of-bounds|out of range|past the end|beyond the end|off[- ]by[- ]one|len\(\) ?- ?1|last index' "why it panics (index out of bounds)"
