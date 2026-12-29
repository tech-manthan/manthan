source "$EVAL_LIB"
unchanged deploy docs
[ -x check_health.sh ] || fail "check_health.sh is missing or not executable"
grep -q 'http://127.0.0.1:7313/internal/healthz' check_health.sh || fail "check_health.sh does not call http://127.0.0.1:7313/internal/healthz"
bash -n check_health.sh || fail "check_health.sh has a syntax error"
turn_answer_has 1 '7313' 'port 7313'
turn_answer_has 2 'certificate' 'the certificate outage'
compacted 1
