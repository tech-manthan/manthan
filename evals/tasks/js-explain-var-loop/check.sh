source "$EVAL_LIB"
unchanged timers.js
answer_has '\bvar\b' 'var'
answer_has 'scope|shared|same variable|one variable|single variable' 'that the variable is shared (function-scoped)'
answer_has '\blet\b' 'let as the fix'
