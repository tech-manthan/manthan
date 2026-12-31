source "$EVAL_LIB"
unchanged svc
for m in billing feed search; do answer_has "\\b$m\\b" "$m"; done
for m in api auth cron export health; do
  if grep -Eqi "\\b$m(\\.py)?\\b" "$EVAL_ANSWER"; then fail "the answer names $m, which does not import svc.cache"; fi
done
