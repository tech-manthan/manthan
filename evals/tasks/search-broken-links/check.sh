  source "$EVAL_LIB"
  unchanged docs
  [ -f broken.txt ] || fail "broken.txt was not written"
  got="$(sed -e 's/[[:space:]]*$//' -e 's|^\./||' broken.txt | grep -v '^$' | sort)"
  want='docs/api/calls.md: ../old/calls.md
docs/api/index.md: errors.md
docs/faq.md: troubleshooting.md
docs/install.md: config.md'
  [ "$got" = "$want" ] || fail "broken.txt says: $(echo $got)"
