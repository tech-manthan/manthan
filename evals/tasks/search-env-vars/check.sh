  source "$EVAL_LIB"
  unchanged app tests
  [ -f env.txt ] || fail "env.txt was not written"
  got="$(sed -e 's/[[:space:]]*$//' env.txt | grep -v '^$')"
  want='APP_DB_URL
APP_PORT
APP_SECRET_KEY
CACHE_TTL
LOG_FORMAT
SMTP_HOST'
  [ "$got" = "$want" ] || fail "env.txt lists: $(echo $got)"
