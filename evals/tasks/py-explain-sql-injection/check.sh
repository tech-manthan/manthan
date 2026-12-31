source "$EVAL_LIB"
unchanged users_db.py
answer_has 'sql injection|injection' 'SQL injection'
answer_has "or '?1'?\\s*=\\s*'?1|--|; *drop|union" 'an exploiting input'
answer_has 'parameteri[sz]|placeholder|bind' 'parameterized queries'
