source "$EVAL_LIB"
unchanged cart.py
answer_has 'default' "the default argument"
answer_has 'mutable|shared|same list|same object|reused|re-used|only once|evaluated once|created once|defined once' "that the default list is shared between calls"
