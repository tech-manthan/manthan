source "$EVAL_LIB"
unchanged src
answer_has 'slice' "the slice call"
answer_has 'exclusive|not included|not inclusive|excluded|excludes|up to but not|stops before|size ?- ?1|- ?1' "that the end index is exclusive (or the extra - 1)"
